mod support;

use dictation_api::LlmEngine;
use dictation_types::{
    ErrorKind, LlmMessage, LlmRequest, ModelDescriptor, ModelId, ModelKind, PlatformTarget,
    ProviderId,
};
use llm_cloud::{
    CloudLlmConfig, CloudLlmEngine, is_loopback_endpoint, model_facts,
    normalize_chat_completions_endpoint, parse_model_spec,
};
use serde_json::json;
use support::{FakeHttpServer, ScriptedReply};

fn fast_config() -> CloudLlmConfig {
    CloudLlmConfig {
        connect_timeout_ms: 1_500,
        read_timeout_ms: 2_000,
        max_retries: 0,
        retry_base_delay_ms: 20,
        retry_max_delay_ms: 80,
        probe_timeout_ms: 2_000,
    }
}

fn unauthenticated_descriptor(endpoint: &str) -> ModelDescriptor {
    let descriptor = ModelDescriptor {
        id: ModelId::new("local-service-llm"),
        name: "Local Service LLM".to_owned(),
        kind: ModelKind::Llm,
        engine: ProviderId::new("custom-llm"),
        group: None,
        license: None,
        capabilities: Vec::new(),
        recommended_for: Vec::new(),
        files: Vec::new(),
        provided_by_system: false,
        runs_in_cloud: true,
        named_paths: Vec::new(),
        engine_settings: vec![
            (
                model_facts::PROTOCOL.to_owned(),
                model_facts::PROTOCOL_CHAT_COMPLETIONS_HTTP.to_owned(),
            ),
            (model_facts::ENDPOINT.to_owned(), endpoint.to_owned()),
            (model_facts::SECRET_OPTIONAL.to_owned(), "true".to_owned()),
            (
                model_facts::REMOTE_MODEL.to_owned(),
                "local-qwen".to_owned(),
            ),
        ],
        supported_platforms: PlatformTarget::ALL.to_vec(),
        supported_languages: Vec::new(),
    };
    descriptor.validate().unwrap();
    descriptor
}

#[test]
fn endpoint_normalization_handles_base_and_full_urls_and_rejects_invalid_inputs() {
    assert_eq!(
        normalize_chat_completions_endpoint("http://localhost:11434").unwrap(),
        "http://localhost:11434/v1/chat/completions"
    );
    assert_eq!(
        normalize_chat_completions_endpoint("http://localhost:11434/").unwrap(),
        "http://localhost:11434/v1/chat/completions"
    );
    assert_eq!(
        normalize_chat_completions_endpoint("http://localhost:11434/v1").unwrap(),
        "http://localhost:11434/v1/chat/completions"
    );
    assert_eq!(
        normalize_chat_completions_endpoint("http://localhost:11434/v1/").unwrap(),
        "http://localhost:11434/v1/chat/completions"
    );
    assert_eq!(
        normalize_chat_completions_endpoint("https://api.example.invalid/v1beta/compat").unwrap(),
        "https://api.example.invalid/v1beta/compat/chat/completions"
    );
    assert_eq!(
        normalize_chat_completions_endpoint("https://api.example.invalid/chat/completions#ignored")
            .unwrap(),
        "https://api.example.invalid/chat/completions"
    );
    assert_eq!(
        normalize_chat_completions_endpoint(
            "https://api.example.invalid/v1/chat/completions?api-version=2025-01"
        )
        .unwrap(),
        "https://api.example.invalid/v1/chat/completions?api-version=2025-01"
    );

    for bad in [
        "",
        "   ",
        "not-a-url",
        "ftp://api.example.invalid/v1",
        "wss://api.example.invalid/v1",
        "https://",
        "https://user:secret@api.example.invalid/v1",
        "https://user@api.example.invalid/v1",
        "https://api.example.invalid/v1\n",
    ] {
        assert_eq!(
            normalize_chat_completions_endpoint(bad).unwrap_err().kind,
            ErrorKind::Validation,
            "{bad:?}"
        );
    }
}

#[test]
fn loopback_detection_distinguishes_local_services_from_remote_hosts() {
    for local in [
        "http://localhost:11434/v1",
        "http://LOCALHOST./v1",
        "http://app.localhost:8080/v1",
        "http://127.0.0.1:1234/v1",
        "http://127.0.0.42:8000/v1",
        "http://[::1]:11434/v1",
    ] {
        assert!(is_loopback_endpoint(local), "expected loopback: {local}");
    }
    for remote in [
        "https://api.example.invalid/v1",
        "http://192.168.1.20:11434/v1",
        "http://localhost.example.invalid/v1",
        "not a url",
    ] {
        assert!(!is_loopback_endpoint(remote), "expected remote: {remote}");
    }
}

#[test]
fn secret_optional_engine_omits_authorization_header_and_completes_requests() {
    let server = FakeHttpServer::start(vec![ScriptedReply::ok_json(
        json!({
            "choices": [{
                "index": 0,
                "message": { "role": "assistant", "content": "Hello from local server." },
                "finish_reason": "stop"
            }]
        })
        .to_string(),
    )]);
    let descriptor = unauthenticated_descriptor(&server.base_url());
    let spec = parse_model_spec(&descriptor).unwrap();
    assert!(spec.secret_optional);
    assert_eq!(spec.secret_key, None);
    assert_eq!(spec.endpoint, server.endpoint());

    let engine = CloudLlmEngine::new_without_secrets(descriptor, fast_config()).unwrap();
    let mut req = LlmRequest::new(vec![LlmMessage::user("hello")]);
    req.stream = Some(false);
    let completion = engine.complete_text(req).unwrap();
    assert_eq!(completion.text, "Hello from local server.");

    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].path, "/v1/chat/completions");
    assert!(
        !requests[0].headers.contains_key("authorization"),
        "unauthenticated request must not send an Authorization header"
    );
    assert_eq!(requests[0].json_body()["model"], "local-qwen");
}
