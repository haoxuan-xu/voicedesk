use dictation_types::{ErrorKind, ModelDescriptor, ModelId, ModelKind, PlatformTarget, ProviderId};
use llm_cloud::{ProtocolKind, capabilities_of, model_facts, parse_model_spec};

fn cloud_llm(settings: Vec<(&str, &str)>) -> ModelDescriptor {
    ModelDescriptor {
        id: ModelId::new("cloud-llm-sample"),
        name: "Sample Cloud LLM".to_owned(),
        kind: ModelKind::Llm,
        engine: ProviderId::new("provider-a"),
        group: None,
        license: None,
        capabilities: Vec::new(),
        recommended_for: Vec::new(),
        files: Vec::new(),
        provided_by_system: false,
        runs_in_cloud: true,
        named_paths: Vec::new(),
        engine_settings: settings
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect(),
        supported_platforms: vec![PlatformTarget::MacosArm64, PlatformTarget::LinuxX64],
        supported_languages: Vec::new(),
    }
}

fn valid_settings() -> Vec<(&'static str, &'static str)> {
    vec![
        (
            model_facts::PROTOCOL,
            model_facts::PROTOCOL_CHAT_COMPLETIONS_HTTP,
        ),
        (
            model_facts::ENDPOINT,
            "https://api.example.invalid/v1/chat/completions",
        ),
        (model_facts::SECRET_KEY, "provider_a.api_key"),
        (model_facts::REMOTE_MODEL, "sample-chat-v1"),
    ]
}

#[test]
fn parses_minimal_and_full_catalog_entries() {
    let minimal = cloud_llm(valid_settings());
    let spec = parse_model_spec(&minimal).expect("valid minimal entry");
    assert_eq!(spec.protocol, ProtocolKind::ChatCompletionsHttp);
    assert_eq!(
        spec.endpoint,
        "https://api.example.invalid/v1/chat/completions"
    );
    assert_eq!(spec.secret_key.as_deref(), Some("provider_a.api_key"));
    assert!(!spec.secret_optional);
    assert_eq!(spec.remote_model, "sample-chat-v1");
    assert_eq!(spec.reasoning_effort, None);
    assert!(!spec.caps.operates_locally);
    assert!(spec.caps.supports_streaming);
    assert_eq!(spec.caps.max_context_tokens, None);

    let mut full_settings = valid_settings();
    full_settings.push((model_facts::MAX_CONTEXT_TOKENS, "128000"));
    full_settings.push((model_facts::REASONING_EFFORT, "none"));
    let full = cloud_llm(full_settings);
    let spec = parse_model_spec(&full).expect("valid full entry");
    assert_eq!(spec.caps.max_context_tokens, Some(128_000));
    assert_eq!(spec.reasoning_effort.as_deref(), Some("none"));
    assert_eq!(capabilities_of(&full).unwrap(), spec.caps);
}

#[test]
fn rejects_non_llm_and_non_cloud_descriptors() {
    let mut asr = cloud_llm(valid_settings());
    asr.kind = ModelKind::Asr;
    assert_eq!(
        parse_model_spec(&asr).unwrap_err().kind,
        ErrorKind::Validation
    );

    let mut system = cloud_llm(valid_settings());
    system.runs_in_cloud = false;
    system.provided_by_system = true;
    assert_eq!(
        parse_model_spec(&system).unwrap_err().kind,
        ErrorKind::Validation
    );
}

#[test]
fn rejects_missing_or_invalid_engine_settings() {
    for missing_key in [
        model_facts::PROTOCOL,
        model_facts::ENDPOINT,
        model_facts::SECRET_KEY,
        model_facts::REMOTE_MODEL,
    ] {
        let settings: Vec<_> = valid_settings()
            .into_iter()
            .filter(|(k, _)| *k != missing_key)
            .collect();
        let err = parse_model_spec(&cloud_llm(settings)).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Validation);
        assert!(err.message.contains(missing_key), "{err}");
    }

    let bad_cases = [
        (model_facts::PROTOCOL, "unknown-protocol"),
        (model_facts::ENDPOINT, "wss://api.example.invalid/ws"),
        (model_facts::ENDPOINT, "not a url"),
        (model_facts::ENDPOINT, "https://"),
        (model_facts::ENDPOINT, "http://:8080/v1/chat/completions"),
        (
            model_facts::ENDPOINT,
            "https://user:pass@api.example.invalid/v1/chat/completions",
        ),
        (model_facts::SECRET_KEY, "   "),
        (model_facts::SECRET_OPTIONAL, "yes"),
        (model_facts::REMOTE_MODEL, "bad\nmodel"),
        (model_facts::MAX_CONTEXT_TOKENS, "0"),
        (model_facts::MAX_CONTEXT_TOKENS, "large"),
        (model_facts::REASONING_EFFORT, "   "),
    ];
    for (key, bad_value) in bad_cases {
        let mut settings: Vec<_> = valid_settings()
            .into_iter()
            .filter(|(k, _)| *k != key)
            .collect();
        settings.push((key, bad_value));
        let err = parse_model_spec(&cloud_llm(settings)).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Validation, "{key}={bad_value}: {err}");
    }
}
