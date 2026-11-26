use dictation_types::{ErrorKind, ProviderId};
use llm_local::{LLAMA_CPP_ENGINE_ID, LlmLocalConfig};

#[test]
fn bundled_config_is_valid_on_every_desktop_platform() {
    for platform in ["macos", "windows", "linux"] {
        let config = LlmLocalConfig::bundled_for_platform(platform)
            .unwrap_or_else(|err| panic!("bundled config invalid on {platform}: {err}"));
        assert!(config.handshake_timeout_ms > 0);
        assert!(config.availability_timeout_ms > 0);
        assert!(config.load_timeout_ms > 0);
        assert!(config.idle_timeout_ms > 0);
        assert!(config.thread_share > 0.0 && config.thread_share <= 1.0);
        assert!(config.penalty_last_n > 0);
        assert!(config.threads() >= 1);
        let provider = config
            .execution_provider_for(&ProviderId::new(LLAMA_CPP_ENGINE_ID))
            .unwrap_or_else(|err| panic!("missing llama-cpp provider on {platform}: {err}"));
        assert!(!provider.is_empty());
    }
    let current = LlmLocalConfig::bundled().expect("bundled config for current platform");
    assert_eq!(
        current.for_model_load().availability_timeout_ms,
        current.load_timeout_ms
    );
}

#[test]
fn invalid_json_shapes_and_missing_or_unknown_fields_are_refused() {
    let cases = [
        "",
        "not json",
        "[]",
        "[5000, 5000, 30000]",
        "{}",
        r#"{"handshakeTimeoutMs": 5000, "availabilityTimeoutMs": 5000}"#,
        r#"{"handshakeTimeoutMs": 5000, "availabilityTimeoutMs": 5000, "loadTimeoutMs": 120000, "idleTimeoutMs": 30000, "threadShare": 0.5, "penaltyLastN": 256, "executionProviders": {"macos": {"llama-cpp": "gpu"}}, "extra": 1}"#,
        r#"{"handshakeTimeoutMs": "5000", "availabilityTimeoutMs": 5000, "loadTimeoutMs": 120000, "idleTimeoutMs": 30000, "threadShare": 0.5, "penaltyLastN": 256, "executionProviders": {"macos": {"llama-cpp": "gpu"}}}"#,
        r#"{"handshakeTimeoutMs": -1, "availabilityTimeoutMs": 5000, "loadTimeoutMs": 120000, "idleTimeoutMs": 30000, "threadShare": 0.5, "penaltyLastN": 256, "executionProviders": {"macos": {"llama-cpp": "gpu"}}}"#,
        r#"{"handshakeTimeoutMs": 5000, "availabilityTimeoutMs": 5000, "loadTimeoutMs": 120000, "idleTimeoutMs": 30000, "threadShare": 0.5, "penaltyLastN": 256, "executionProviders": {"solaris": {"llama-cpp": "cpu"}}}"#,
    ];
    for raw in cases {
        let err = LlmLocalConfig::from_json_for_platform(raw, "macos").expect_err(raw);
        assert_eq!(err.kind, ErrorKind::Validation, "{raw}: {err}");
    }
}

#[test]
fn invalid_numeric_bounds_and_missing_provider_are_refused() {
    let valid = LlmLocalConfig::bundled().unwrap();
    let invalid_cases = [
        LlmLocalConfig {
            handshake_timeout_ms: 0,
            ..valid.clone()
        },
        LlmLocalConfig {
            availability_timeout_ms: 0,
            ..valid.clone()
        },
        LlmLocalConfig {
            load_timeout_ms: 0,
            ..valid.clone()
        },
        LlmLocalConfig {
            idle_timeout_ms: 0,
            ..valid.clone()
        },
        LlmLocalConfig {
            thread_share: 0.0,
            ..valid.clone()
        },
        LlmLocalConfig {
            thread_share: 1.5,
            ..valid.clone()
        },
        LlmLocalConfig {
            penalty_last_n: 0,
            ..valid.clone()
        },
        LlmLocalConfig {
            execution_providers: Default::default(),
            ..valid.clone()
        },
    ];
    for config in invalid_cases {
        let err = config.validate().expect_err("invalid config must fail");
        assert_eq!(err.kind, ErrorKind::Validation, "{config:?}: {err}");
    }
    assert_eq!(
        valid
            .execution_provider_for(&ProviderId::new("unknown-engine"))
            .unwrap_err()
            .kind,
        ErrorKind::Validation
    );
}
