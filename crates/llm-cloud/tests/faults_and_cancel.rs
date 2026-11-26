mod support;

use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use dictation_api::{LlmEngine, SecretStore};
use dictation_types::{AppError, ErrorKind, LlmMessage, LlmRequest};
use llm_cloud::{CloudLlmConfig, CloudLlmEngine};
use serde_json::json;
use support::{FakeHttpServer, MemorySecretStore, ScriptedReply, test_descriptor};

fn fast_config(read_timeout_ms: u64, max_retries: u32) -> CloudLlmConfig {
    CloudLlmConfig {
        connect_timeout_ms: 2_000,
        read_timeout_ms,
        max_retries,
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
fn missing_or_blank_secret_returns_secret_missing_without_making_http_requests() {
    let server = FakeHttpServer::start(vec![ScriptedReply::ok_json(
        json!({
            "choices": [{ "index": 0, "message": { "role": "assistant", "content": "Recovered" } }]
        })
        .to_string(),
    )]);
    let secrets = Arc::new(MemorySecretStore::default());
    let engine = CloudLlmEngine::new(
        test_descriptor(&server.endpoint(), None),
        Arc::clone(&secrets) as Arc<dyn SecretStore>,
        fast_config(2_000, 2),
    )
    .unwrap();

    let missing = engine
        .complete_text(correction_request(Some(false)))
        .unwrap_err();
    assert_eq!(missing.kind, ErrorKind::SecretMissing);
    assert!(!missing.retryable);

    secrets.set("test.api_key", "   \t ");
    let blank = engine
        .complete_text(correction_request(Some(false)))
        .unwrap_err();
    assert_eq!(blank.kind, ErrorKind::SecretMissing);
    assert!(!blank.retryable);
    assert!(server.requests().is_empty());

    secrets.set("test.api_key", "sk-live");
    let ok = engine
        .complete_text(correction_request(Some(false)))
        .unwrap();
    assert_eq!(ok.text, "Recovered");
    assert_eq!(server.requests().len(), 1);

    secrets.delete("test.api_key");
    let removed = engine
        .complete_text(correction_request(Some(false)))
        .unwrap_err();
    assert_eq!(removed.kind, ErrorKind::SecretMissing);
    assert_eq!(server.requests().len(), 1);

    secrets.fail_with(Some(AppError::secret("keychain unavailable")));
    let store_err = engine
        .complete_text(correction_request(Some(false)))
        .unwrap_err();
    assert_eq!(store_err.kind, ErrorKind::SecretStore);
}

#[test]
fn http_401_and_403_map_to_authentication_failed_and_never_retry() {
    let server = FakeHttpServer::start(vec![
        ScriptedReply::error_json(
            401,
            json!({ "error": { "message": "Invalid API key", "code": "invalid_api_key" } })
                .to_string(),
        ),
        ScriptedReply::error_json(
            403,
            json!({ "error": { "message": "Permission denied" } }).to_string(),
        ),
    ]);
    let secrets = MemorySecretStore::with_secret("test.api_key", "sk-bad");
    let engine = CloudLlmEngine::new(
        test_descriptor(&server.endpoint(), None),
        secrets,
        fast_config(2_000, 2),
    )
    .unwrap();

    let err_401 = engine
        .complete_text(correction_request(Some(false)))
        .unwrap_err();
    assert_eq!(err_401.kind, ErrorKind::AuthenticationFailed);
    assert!(!err_401.retryable);
    assert_eq!(server.requests().len(), 1);

    let err_403 = engine
        .complete_text(correction_request(Some(false)))
        .unwrap_err();
    assert_eq!(err_403.kind, ErrorKind::AuthenticationFailed);
    assert!(!err_403.retryable);
    assert_eq!(server.requests().len(), 2);
}

#[test]
fn rate_limits_and_server_errors_retry_and_stay_retryable_when_exhausted() {
    let server_recover = FakeHttpServer::start(vec![
        ScriptedReply::error_with_header(
            429,
            "Retry-After",
            "0",
            json!({ "error": { "message": "Slow down" } }).to_string(),
        ),
        ScriptedReply::error_json(
            503,
            json!({ "error": { "message": "Overloaded" } }).to_string(),
        ),
        ScriptedReply::ok_json(
            json!({
                "choices": [{ "index": 0, "message": { "role": "assistant", "content": "After retry" } }]
            })
            .to_string(),
        ),
    ]);
    let secrets = MemorySecretStore::with_secret("test.api_key", "sk-retry");
    let engine = CloudLlmEngine::new(
        test_descriptor(&server_recover.endpoint(), None),
        Arc::clone(&secrets) as Arc<dyn SecretStore>,
        fast_config(2_000, 2),
    )
    .unwrap();
    let recovered = engine
        .complete_text(correction_request(Some(false)))
        .unwrap();
    assert_eq!(recovered.text, "After retry");
    assert_eq!(server_recover.requests().len(), 3);

    let server_429 = FakeHttpServer::start(vec![
        ScriptedReply::error_json(429, r#"{"error":{"message":"Too many requests"}}"#),
        ScriptedReply::error_json(429, r#"{"error":{"message":"Too many requests"}}"#),
    ]);
    let engine_429 = CloudLlmEngine::new(
        test_descriptor(&server_429.endpoint(), None),
        Arc::clone(&secrets) as Arc<dyn SecretStore>,
        fast_config(2_000, 1),
    )
    .unwrap();
    let err_429 = engine_429
        .complete_text(correction_request(Some(false)))
        .unwrap_err();
    assert_eq!(err_429.kind, ErrorKind::RateLimited);
    assert!(err_429.retryable);
    assert_eq!(server_429.requests().len(), 2);

    let server_5xx = FakeHttpServer::start(vec![
        ScriptedReply::error_json(500, r#"{"error":{"message":"Internal failure"}}"#),
        ScriptedReply::error_json(502, r#"{"error":{"message":"Bad gateway"}}"#),
        ScriptedReply::error_json(504, r#"{"error":{"message":"Gateway timeout"}}"#),
    ]);
    let engine_500 = CloudLlmEngine::new(
        test_descriptor(&server_5xx.endpoint(), None),
        Arc::clone(&secrets) as Arc<dyn SecretStore>,
        fast_config(2_000, 1),
    )
    .unwrap();
    let err_500 = engine_500
        .complete_text(correction_request(Some(false)))
        .unwrap_err();
    assert_eq!(err_500.kind, ErrorKind::LlmEngine);
    assert!(err_500.retryable);
    assert_eq!(server_5xx.requests().len(), 2);

    let engine_504 = CloudLlmEngine::new(
        test_descriptor(&server_5xx.endpoint(), None),
        Arc::clone(&secrets) as Arc<dyn SecretStore>,
        fast_config(2_000, 0),
    )
    .unwrap();
    let err_504 = engine_504
        .complete_text(correction_request(Some(false)))
        .unwrap_err();
    assert_eq!(err_504.kind, ErrorKind::Timeout);
    assert!(err_504.retryable);

    let server_400 = FakeHttpServer::start(vec![ScriptedReply::error_json(
        400,
        r#"{"error":{"message":"Bad payload"}}"#,
    )]);
    let engine_400 = CloudLlmEngine::new(
        test_descriptor(&server_400.endpoint(), None),
        secrets,
        fast_config(2_000, 2),
    )
    .unwrap();
    let err_400 = engine_400
        .complete_text(correction_request(Some(false)))
        .unwrap_err();
    assert_eq!(err_400.kind, ErrorKind::LlmEngine);
    assert!(!err_400.retryable);
    assert_eq!(server_400.requests().len(), 1);
}

#[test]
fn header_and_stream_read_timeouts_map_to_retryable_timeout() {
    let server = FakeHttpServer::start(vec![
        ScriptedReply::HangHeaders(Duration::from_secs(2)),
        ScriptedReply::Sse {
            chunks: vec![
                (
                    Duration::ZERO,
                    format!(
                        "data: {}\n\n",
                        json!({
                            "choices": [{ "index": 0, "delta": { "content": "First" }, "finish_reason": null }]
                        })
                    )
                    .into_bytes(),
                ),
                (Duration::from_secs(2), b"data: [DONE]\n\n".to_vec()),
            ],
        },
    ]);
    let secrets = MemorySecretStore::with_secret("test.api_key", "sk-timeout");
    let engine = CloudLlmEngine::new(
        test_descriptor(&server.endpoint(), None),
        secrets,
        fast_config(150, 0),
    )
    .unwrap();

    let header_timeout = engine
        .complete_text(correction_request(Some(false)))
        .unwrap_err();
    assert_eq!(header_timeout.kind, ErrorKind::Timeout);
    assert!(header_timeout.retryable);

    let mut stream = engine.complete(correction_request(Some(true))).unwrap();
    assert_eq!(stream.next().unwrap().unwrap().delta, "First");
    let chunk_timeout = stream.next().unwrap().unwrap_err();
    assert_eq!(chunk_timeout.kind, ErrorKind::Timeout);
    assert!(chunk_timeout.retryable);
}

#[test]
fn interrupt_cancels_in_flight_headers_streaming_reads_and_retry_backoff() {
    let server_headers =
        FakeHttpServer::start(vec![ScriptedReply::HangHeaders(Duration::from_secs(5))]);
    let secrets = MemorySecretStore::with_secret("test.api_key", "sk-cancel");
    let engine_headers = Arc::new(
        CloudLlmEngine::new(
            test_descriptor(&server_headers.endpoint(), None),
            Arc::clone(&secrets) as Arc<dyn SecretStore>,
            fast_config(5_000, 0),
        )
        .unwrap(),
    );
    let stopper = Arc::clone(&engine_headers);
    let handle = thread::spawn(move || {
        thread::sleep(Duration::from_millis(80));
        stopper.interrupt();
    });
    let started = Instant::now();
    let err = engine_headers
        .complete_text(correction_request(Some(false)))
        .unwrap_err();
    handle.join().unwrap();
    assert_eq!(err.kind, ErrorKind::Cancelled);
    assert!(started.elapsed() < Duration::from_secs(2));

    let server_stream = FakeHttpServer::start(vec![ScriptedReply::Sse {
        chunks: vec![
            (
                Duration::ZERO,
                format!(
                    "data: {}\n\n",
                    json!({
                        "choices": [{ "index": 0, "delta": { "content": "Start" }, "finish_reason": null }]
                    })
                )
                .into_bytes(),
            ),
            (Duration::from_secs(5), b"data: [DONE]\n\n".to_vec()),
        ],
    }]);
    let engine_stream = Arc::new(
        CloudLlmEngine::new(
            test_descriptor(&server_stream.endpoint(), None),
            Arc::clone(&secrets) as Arc<dyn SecretStore>,
            fast_config(5_000, 0),
        )
        .unwrap(),
    );
    let mut stream = engine_stream
        .complete(correction_request(Some(true)))
        .unwrap();
    assert_eq!(stream.next().unwrap().unwrap().delta, "Start");
    let stopper = Arc::clone(&engine_stream);
    let handle = thread::spawn(move || {
        thread::sleep(Duration::from_millis(80));
        stopper.interrupt();
    });
    let started = Instant::now();
    let err = stream.next().unwrap().unwrap_err();
    handle.join().unwrap();
    assert_eq!(err.kind, ErrorKind::Cancelled);
    assert!(started.elapsed() < Duration::from_secs(2));

    let server_backoff = FakeHttpServer::start(vec![
        ScriptedReply::error_json(429, r#"{"error":{"message":"Rate limited"}}"#),
        ScriptedReply::ok_json(r#"{"choices":[]}"#),
    ]);
    let slow_backoff = CloudLlmConfig {
        connect_timeout_ms: 2_000,
        read_timeout_ms: 2_000,
        max_retries: 2,
        retry_base_delay_ms: 4_000,
        retry_max_delay_ms: 4_000,
        probe_timeout_ms: 2_000,
    };
    let engine_backoff = Arc::new(
        CloudLlmEngine::new(
            test_descriptor(&server_backoff.endpoint(), None),
            secrets,
            slow_backoff,
        )
        .unwrap(),
    );
    let stopper = Arc::clone(&engine_backoff);
    let handle = thread::spawn(move || {
        thread::sleep(Duration::from_millis(120));
        stopper.interrupt();
    });
    let started = Instant::now();
    let err = engine_backoff
        .complete_text(correction_request(Some(false)))
        .unwrap_err();
    handle.join().unwrap();
    assert_eq!(err.kind, ErrorKind::Cancelled);
    assert!(started.elapsed() < Duration::from_secs(2));
    assert_eq!(server_backoff.requests().len(), 1);
}

#[test]
fn in_band_errors_refusals_and_http_408_are_mapped_cleanly() {
    let server = FakeHttpServer::start(vec![
        ScriptedReply::sse_text(vec![&format!(
            "data: {}\n\n",
            json!({ "error": { "message": "Upstream stream error", "code": "server_error" } })
        )]),
        ScriptedReply::ok_json(
            json!({
                "choices": [{
                    "index": 0,
                    "message": { "role": "assistant", "content": null, "refusal": "Cannot comply" }
                }]
            })
            .to_string(),
        ),
        ScriptedReply::error_json(408, r#"{"error":{"message":"Request timed out"}}"#),
    ]);
    let secrets = MemorySecretStore::with_secret("test.api_key", "sk-edge");
    let engine = CloudLlmEngine::new(
        test_descriptor(&server.endpoint(), None),
        secrets,
        fast_config(2_000, 0),
    )
    .unwrap();

    let stream_err = engine
        .complete_text(correction_request(Some(true)))
        .unwrap_err();
    assert_eq!(stream_err.kind, ErrorKind::LlmEngine);
    assert!(!stream_err.retryable);

    let refusal_err = engine
        .complete_text(correction_request(Some(false)))
        .unwrap_err();
    assert_eq!(refusal_err.kind, ErrorKind::LlmEngine);
    assert!(!refusal_err.retryable);

    let err_408 = engine
        .complete_text(correction_request(Some(false)))
        .unwrap_err();
    assert_eq!(err_408.kind, ErrorKind::Timeout);
    assert!(err_408.retryable);
}
