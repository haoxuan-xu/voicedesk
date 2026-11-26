mod support;

use std::collections::BTreeSet;
use std::time::Duration;

use dictation_api::LlmEngine;
use dictation_types::{ErrorKind, LlmMessage, LlmRequest, ModelId, TokenUsage};
use llm_cloud::{CloudLlmConfig, CloudLlmEngine};
use serde_json::json;
use support::{FakeHttpServer, MemorySecretStore, ScriptedReply, test_descriptor};

fn fast_config() -> CloudLlmConfig {
    CloudLlmConfig {
        connect_timeout_ms: 2_000,
        read_timeout_ms: 2_000,
        max_retries: 0,
        retry_base_delay_ms: 20,
        retry_max_delay_ms: 80,
        probe_timeout_ms: 2_000,
    }
}

fn correction_request(stream: Option<bool>) -> LlmRequest {
    let mut req = LlmRequest::new(vec![
        LlmMessage::system("Fix typos only."),
        LlmMessage::user("We meet at three pm."),
    ]);
    req.stream = stream;
    req
}

#[test]
fn non_streaming_completion_returns_text_usage_and_sends_only_prompt_and_text() {
    let server = FakeHttpServer::start(vec![ScriptedReply::ok_json(
        json!({
            "id": "chatcmpl-1",
            "object": "chat.completion",
            "choices": [{
                "index": 0,
                "message": { "role": "assistant", "content": "We meet at 3 pm." },
                "finish_reason": "stop"
            }],
            "usage": {
                "prompt_tokens": 18,
                "completion_tokens": 6,
                "total_tokens": 24
            }
        })
        .to_string(),
    )]);
    let secrets = MemorySecretStore::with_secret("test.api_key", "sk-test-token");
    let engine = CloudLlmEngine::new(
        test_descriptor(&server.endpoint(), None),
        secrets,
        fast_config(),
    )
    .unwrap();

    assert_eq!(engine.id().as_str(), "test-cloud/test-cloud-llm");
    assert!(!engine.capabilities().operates_locally);
    assert!(engine.capabilities().supports_streaming);
    assert_eq!(engine.capabilities().max_context_tokens, Some(32_768));

    let mut req = correction_request(Some(false));
    req.model_id = Some(ModelId::new("test-cloud-llm"));
    req.temperature = Some(0.2);
    req.max_tokens = Some(128);

    let completion = engine.complete_text(req).unwrap();
    assert_eq!(completion.text, "We meet at 3 pm.");
    assert_eq!(
        completion.usage,
        Some(TokenUsage {
            prompt_tokens: 18,
            completion_tokens: 6,
            total_tokens: 24,
        })
    );

    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].method, "POST");
    assert_eq!(requests[0].path, "/v1/chat/completions");
    assert_eq!(
        requests[0].headers.get("authorization").map(String::as_str),
        Some("Bearer sk-test-token")
    );
    assert_eq!(
        requests[0].headers.get("content-type").map(String::as_str),
        Some("application/json")
    );
    assert_eq!(
        requests[0].headers.get("accept").map(String::as_str),
        Some("application/json")
    );

    let body = requests[0].json_body();
    let keys: BTreeSet<&str> = body
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        BTreeSet::from(["max_tokens", "messages", "model", "stream", "temperature"])
    );
    assert_eq!(body["model"], "remote-chat-model");
    assert_eq!(body["stream"], false);
    assert_eq!(body["max_tokens"], 128);
    assert_eq!(
        body["messages"],
        json!([
            { "role": "system", "content": "Fix typos only." },
            { "role": "user", "content": "We meet at three pm." }
        ])
    );
}

#[test]
fn streaming_sse_decodes_incremental_utf8_chunks_comments_usage_and_reasoning_effort() {
    let cjk_event = format!(
        "data: {}\n\n",
        json!({
            "choices": [{ "index": 0, "delta": { "content": "修正后的文字" }, "finish_reason": null }]
        })
    );
    let split_at = cjk_event.find("修").unwrap() + 1;
    let first_half = cjk_event.as_bytes()[..split_at].to_vec();
    let second_half = cjk_event.as_bytes()[split_at..].to_vec();

    let server = FakeHttpServer::start(vec![ScriptedReply::Sse {
        chunks: vec![
            (Duration::ZERO, b": keep-alive\n\n".to_vec()),
            (
                Duration::ZERO,
                format!(
                    "data: {}\n\n",
                    json!({
                        "choices": [{ "index": 0, "delta": { "role": "assistant", "reasoning_content": "thinking..." }, "finish_reason": null }]
                    })
                )
                .into_bytes(),
            ),
            (Duration::ZERO, first_half),
            (Duration::ZERO, second_half),
            (
                Duration::ZERO,
                format!(
                    "data: {}\n\n",
                    json!({
                        "choices": [{ "index": 0, "delta": { "content": "。" }, "finish_reason": "stop" }]
                    })
                )
                .into_bytes(),
            ),
            (
                Duration::ZERO,
                format!(
                    "data: {}\n\ndata: [DONE]\n\n",
                    json!({
                        "choices": [],
                        "usage": { "prompt_tokens": 10, "completion_tokens": 7, "total_tokens": 17 }
                    })
                )
                .into_bytes(),
            ),
        ],
    }]);

    let secrets = MemorySecretStore::with_secret("test.api_key", "sk-stream-key");
    let engine = CloudLlmEngine::new(
        test_descriptor(&server.endpoint(), Some("none")),
        secrets,
        fast_config(),
    )
    .unwrap();

    let chunks: Vec<_> = engine
        .complete(correction_request(None))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();

    assert_eq!(chunks.len(), 3);
    assert_eq!(chunks[0].delta, "修正后的文字");
    assert!(!chunks[0].is_final);
    assert_eq!(chunks[1].delta, "。");
    assert!(!chunks[1].is_final);
    assert_eq!(chunks[2].delta, "");
    assert!(chunks[2].is_final);
    assert_eq!(chunks[2].usage, Some(TokenUsage::new(10, 7)));

    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0].headers.get("accept").map(String::as_str),
        Some("text/event-stream")
    );
    let body = requests[0].json_body();
    let keys: BTreeSet<&str> = body
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        BTreeSet::from(["messages", "model", "reasoning_effort", "stream"])
    );
    assert_eq!(body["stream"], true);
    assert_eq!(body["reasoning_effort"], "none");
}

#[test]
fn streaming_sse_accepts_finish_reason_without_done_and_errors_on_truncated_stream() {
    let server = FakeHttpServer::start(vec![
        ScriptedReply::sse_text(vec![&format!(
            "data: {}\n\n",
            json!({
                "choices": [{ "index": 0, "delta": { "content": "Done" }, "finish_reason": "stop" }]
            })
        )]),
        ScriptedReply::sse_text(vec![&format!(
            "data: {}\n\n",
            json!({
                "choices": [{ "index": 0, "delta": { "content": "Half" }, "finish_reason": null }]
            })
        )]),
    ]);
    let secrets = MemorySecretStore::with_secret("test.api_key", "sk-key");
    let engine = CloudLlmEngine::new(
        test_descriptor(&server.endpoint(), None),
        secrets,
        fast_config(),
    )
    .unwrap();

    let ok = engine
        .complete_text(correction_request(Some(true)))
        .unwrap();
    assert_eq!(ok.text, "Done");

    let err = engine
        .complete_text(correction_request(Some(true)))
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Network);
    assert!(err.retryable);
}

#[test]
fn length_finish_reason_marks_streaming_and_non_streaming_completions_truncated() {
    let server = FakeHttpServer::start(vec![
        ScriptedReply::sse_text(vec![
            &format!(
                "data: {}\n\n",
                json!({
                    "choices": [{ "index": 0, "delta": { "content": "Cut off" }, "finish_reason": "length" }]
                })
            ),
            "data: [DONE]\n\n",
        ]),
        ScriptedReply::ok_json(
            json!({
                "choices": [{
                    "index": 0,
                    "message": { "content": "Also cut off" },
                    "finish_reason": "length"
                }]
            })
            .to_string(),
        ),
    ]);
    let secrets = MemorySecretStore::with_secret("test.api_key", "sk-key");
    let engine = CloudLlmEngine::new(
        test_descriptor(&server.endpoint(), None),
        secrets,
        fast_config(),
    )
    .unwrap();

    let streamed = engine
        .complete_text(correction_request(Some(true)))
        .unwrap();
    assert_eq!(streamed.text, "Cut off");
    assert!(streamed.truncated);

    let batch = engine
        .complete_text(correction_request(Some(false)))
        .unwrap();
    assert_eq!(batch.text, "Also cut off");
    assert!(batch.truncated);
}

#[test]
fn validates_request_before_contacting_server() {
    let server = FakeHttpServer::start(Vec::new());
    let secrets = MemorySecretStore::with_secret("test.api_key", "sk-valid");
    let engine = CloudLlmEngine::new(
        test_descriptor(&server.endpoint(), None),
        secrets,
        fast_config(),
    )
    .unwrap();

    let wrong_model = LlmRequest::new(vec![LlmMessage::user("hi")]).with_model(ModelId::new("x"));
    assert_eq!(
        engine.complete_text(wrong_model).unwrap_err().kind,
        ErrorKind::Validation
    );

    let empty = LlmRequest::new(Vec::new());
    assert_eq!(
        engine.complete_text(empty).unwrap_err().kind,
        ErrorKind::Validation
    );

    let mut bad_temp = LlmRequest::new(vec![LlmMessage::user("hi")]);
    bad_temp.temperature = Some(-0.1);
    assert_eq!(
        engine.complete_text(bad_temp).unwrap_err().kind,
        ErrorKind::Validation
    );

    let mut zero_tokens = LlmRequest::new(vec![LlmMessage::user("hi")]);
    zero_tokens.max_tokens = Some(0);
    assert_eq!(
        engine.complete_text(zero_tokens).unwrap_err().kind,
        ErrorKind::Validation
    );

    assert!(server.requests().is_empty());
}

#[test]
fn reports_truncated_when_finish_reason_is_length_in_streaming_and_non_streaming_modes() {
    let server = FakeHttpServer::start(vec![
        ScriptedReply::ok_json(
            json!({
                "choices": [{
                    "index": 0,
                    "message": { "role": "assistant", "content": "Cut off" },
                    "finish_reason": "length"
                }]
            })
            .to_string(),
        ),
        ScriptedReply::sse_text(vec![
            &format!(
                "data: {}\n\n",
                json!({
                    "choices": [{ "index": 0, "delta": { "content": "Half" }, "finish_reason": "length" }]
                })
            ),
            "data: [DONE]\n\n",
        ]),
    ]);
    let secrets = MemorySecretStore::with_secret("test.api_key", "sk-key");
    let engine = CloudLlmEngine::new(
        test_descriptor(&server.endpoint(), None),
        secrets,
        fast_config(),
    )
    .unwrap();

    let non_stream = engine
        .complete_text(correction_request(Some(false)))
        .unwrap();
    assert_eq!(non_stream.text, "Cut off");
    assert!(non_stream.truncated);

    let streamed = engine
        .complete_text(correction_request(Some(true)))
        .unwrap();
    assert_eq!(streamed.text, "Half");
    assert!(streamed.truncated);
}
