use asr_local::{
    BUNDLED_CONFIG, BackendSpec, LlamaCppSpec, RecognitionTuning, SherpaOnnxSpec, SystemSpeechSpec,
};
use dictation_types::{ErrorKind, ProviderId};
use serde_json::{Value, json};

fn bundled_json() -> Value {
    serde_json::from_str(BUNDLED_CONFIG).expect("the bundled file is JSON")
}

fn changed(change: impl FnOnce(&mut Value)) -> String {
    let mut file = bundled_json();
    change(&mut file);
    file.to_string()
}

fn rejected(change: impl FnOnce(&mut Value)) -> String {
    let err = RecognitionTuning::from_json(&changed(change)).expect_err("must be rejected");
    assert_eq!(err.kind, ErrorKind::Validation);
    err.to_string()
}

#[test]
fn the_bundled_file_loads_and_is_valid() {
    let tuning = RecognitionTuning::bundled().expect("the bundled configuration loads");
    tuning.validate().expect("valid");
    assert!(tuning.threads() >= 1);
    assert_eq!(
        tuning
            .execution_provider_for(&SherpaOnnxSpec::new().engine_id())
            .unwrap(),
        "cpu"
    );
    let system_speech = SystemSpeechSpec::new().engine_id();
    if cfg!(target_os = "macos") {
        assert_eq!(
            tuning.execution_provider_for(&system_speech).unwrap(),
            "system"
        );
    } else {
        let err = tuning
            .execution_provider_for(&system_speech)
            .expect_err("system-speech must not be configured outside macOS");
        assert_eq!(err.kind, ErrorKind::Validation, "{err}");
        assert!(err.message.contains(system_speech.as_str()), "{err}");
    }
    let expected_llama = if cfg!(target_os = "macos") {
        "gpu"
    } else {
        "cpu"
    };
    assert_eq!(
        tuning
            .execution_provider_for(&LlamaCppSpec::new().engine_id())
            .unwrap(),
        expected_llama
    );
    let err = tuning
        .execution_provider_for(&ProviderId::new("unlisted-engine"))
        .expect_err("unlisted engine must fail");
    assert_eq!(err.kind, ErrorKind::Validation, "{err}");
    assert!(err.message.contains("unlisted-engine"), "{err}");
}

#[test]
fn bundled_config_resolves_execution_providers_for_each_desktop_platform() {
    let sherpa = SherpaOnnxSpec::new().engine_id();
    let llama = LlamaCppSpec::new().engine_id();
    let system_speech = SystemSpeechSpec::new().engine_id();

    for (platform, expected_llama) in [("macos", "gpu"), ("windows", "cpu"), ("linux", "cpu")] {
        let tuning = RecognitionTuning::bundled_for_platform(platform)
            .unwrap_or_else(|err| panic!("bundled config failed for {platform}: {err}"));
        tuning.validate().expect("valid");
        assert_eq!(
            tuning.execution_provider_for(&sherpa).unwrap(),
            "cpu",
            "{platform}"
        );
        assert_eq!(
            tuning.execution_provider_for(&llama).unwrap(),
            expected_llama,
            "{platform}"
        );
        if platform == "macos" {
            assert_eq!(
                tuning.execution_provider_for(&system_speech).unwrap(),
                "system",
                "{platform}"
            );
        } else {
            let err = tuning
                .execution_provider_for(&system_speech)
                .expect_err("system-speech must only be configured on macOS");
            assert_eq!(err.kind, ErrorKind::Validation, "{platform}: {err}");
            assert!(
                err.message.contains(system_speech.as_str()),
                "{platform}: {err}"
            );
        }
    }

    for missing_platform in ["ios", "android", "unknown-os"] {
        let err = RecognitionTuning::bundled_for_platform(missing_platform)
            .expect_err("unconfigured platform must fail");
        assert_eq!(err.kind, ErrorKind::Validation, "{missing_platform}: {err}");
        assert!(
            err.message.contains(missing_platform),
            "{missing_platform}: {err}"
        );
    }
}

#[test]
fn values_are_those_written_in_the_file() {
    for (share, per_platform) in [
        (
            0.125f32,
            json!({
                "macos": { "engine-a": "device-mac-a", "engine-b": "device-mac-b" },
                "windows": { "engine-a": "device-win-a", "engine-b": "device-win-b" },
                "linux": { "engine-a": "device-lin-a" }
            }),
        ),
        (
            0.75,
            json!({
                "macos": { "engine-a": "device-c" },
                "windows": { "engine-a": "device-d" }
            }),
        ),
        (1.0, json!({ "linux": { "engine-only": "p" } })),
    ] {
        let json = changed(|f| {
            f["threadShare"] = json!(share);
            f["executionProviders"] = per_platform.clone();
        });
        for (platform, engines) in per_platform.as_object().unwrap() {
            let tuning = RecognitionTuning::from_json_for_platform(&json, platform).expect("valid");
            assert_eq!(tuning.thread_share, share);
            for (engine, expected) in engines.as_object().unwrap() {
                assert_eq!(
                    tuning
                        .execution_provider_for(&ProviderId::new(engine))
                        .unwrap(),
                    expected.as_str().unwrap(),
                    "{platform}.{engine}"
                );
            }
            let err = tuning
                .execution_provider_for(&ProviderId::new("engine-other"))
                .expect_err("unconfigured engine must fail");
            assert_eq!(err.kind, ErrorKind::Validation, "{err}");
            assert!(err.message.contains("engine-other"), "{err}");
        }
    }
}

#[test]
fn platform_validation_checks_every_platform_entry_regardless_of_requested_platform() {
    let invalid_cases = [
        json!({
            "macos": { "engine-a": "device-a" },
            "darwin": { "engine-a": "device-b" }
        }),
        json!({
            "macos": { "engine-a": "device-a" },
            "win": { "engine-a": "device-b" }
        }),
        json!({
            "macos": { "engine-a": "device-a" },
            "windows": {}
        }),
        json!({
            "macos": { "engine-a": "device-a" },
            "windows": { " engine-a": "device-b" }
        }),
        json!({
            "macos": { "engine-a": "device-a" },
            "linux": { "engine-a": " " }
        }),
    ];
    for providers in invalid_cases {
        let json = changed(|f| f["executionProviders"] = providers.clone());
        let err = RecognitionTuning::from_json_for_platform(&json, "macos")
            .expect_err("invalid platform entry must be rejected");
        assert_eq!(err.kind, ErrorKind::Validation, "{providers}: {err}");
    }
}

#[test]
fn a_missing_value_is_an_error_that_names_it() {
    let keys = bundled_json().as_object().unwrap().clone();
    assert!(!keys.is_empty());
    for key in keys.keys() {
        let message = rejected(|f| {
            f.as_object_mut().unwrap().remove(key);
        });
        assert!(message.contains(key.as_str()), "{key}: {message}");
    }
    let diarization_keys = bundled_json()["diarization"].as_object().unwrap().clone();
    assert!(!diarization_keys.is_empty());
    for key in diarization_keys.keys() {
        let message = rejected(|f| {
            f["diarization"].as_object_mut().unwrap().remove(key);
        });
        assert!(message.contains(key.as_str()), "{key}: {message}");
    }
    let timeout_keys = bundled_json()["recognitionTimeout"]
        .as_object()
        .unwrap()
        .clone();
    assert!(!timeout_keys.is_empty());
    for key in timeout_keys.keys() {
        let message = rejected(|f| {
            f["recognitionTimeout"].as_object_mut().unwrap().remove(key);
        });
        assert!(message.contains(key.as_str()), "{key}: {message}");
    }
    let asset_keys = bundled_json()["systemSpeechAssets"]
        .as_object()
        .unwrap()
        .clone();
    assert!(!asset_keys.is_empty());
    for key in asset_keys.keys() {
        let message = rejected(|f| {
            f["systemSpeechAssets"].as_object_mut().unwrap().remove(key);
        });
        assert!(message.contains(key.as_str()), "{key}: {message}");
    }
}

#[test]
fn an_unknown_key_is_an_error_not_ignored() {
    let message = rejected(|f| f["executionProvider"] = json!("cpu"));
    assert!(message.contains("executionProvider"), "{message}");
    let message = rejected(|f| f["threadCount"] = json!(4));
    assert!(message.contains("threadCount"), "{message}");
    let message = rejected(|f| f["threadshare"] = json!(0.5));
    assert!(message.contains("threadshare"), "{message}");
    let message = rejected(|f| f["diarization"]["unknown"] = json!(1.0));
    assert!(message.contains("unknown"), "{message}");
    let message = rejected(|f| f["systemSpeechDetection"] = json!({}));
    assert!(message.contains("systemSpeechDetection"), "{message}");
}

#[test]
fn a_value_of_the_wrong_kind_is_an_error() {
    rejected(|f| f["threadShare"] = json!("half"));
    rejected(|f| f["threadShare"] = json!(true));
    rejected(|f| f["threadShare"] = Value::Null);
    rejected(|f| f["threadShare"] = json!([0.5]));
    rejected(|f| f["executionProviders"] = json!("provider-one"));
    rejected(|f| f["executionProviders"] = json!(["provider-one"]));
    rejected(|f| f["executionProviders"] = Value::Null);
    rejected(|f| f["executionProviders"] = json!({}));
    rejected(|f| f["executionProviders"] = json!({ "macos": "provider-one" }));
    rejected(|f| f["executionProviders"] = json!({ "macos": {} }));
    rejected(|f| f["executionProviders"] = json!({ "macos": { "engine-a": 3 } }));
    rejected(|f| f["executionProviders"] = json!({ "macos": { "engine-a": Value::Null } }));
}

#[test]
fn partial_min_interval_accepts_zero_and_rejects_invalid_values() {
    let zero = changed(|f| f["partialMinIntervalMs"] = json!(0));
    assert_eq!(
        RecognitionTuning::from_json(&zero)
            .unwrap()
            .partial_min_interval_ms,
        0
    );
    let custom = changed(|f| f["partialMinIntervalMs"] = json!(250));
    assert_eq!(
        RecognitionTuning::from_json(&custom)
            .unwrap()
            .partial_min_interval_ms,
        250
    );
    for bad in [
        json!(-1),
        json!(1.5),
        json!("100"),
        json!(true),
        Value::Null,
    ] {
        rejected(|f| f["partialMinIntervalMs"] = bad);
    }
}

#[test]
fn text_that_is_not_a_configuration_is_an_error() {
    for text in ["", "not json", "[]", "{}", "0.5", "\"provider-one\""] {
        let err = RecognitionTuning::from_json(text).expect_err(text);
        assert_eq!(err.kind, ErrorKind::Validation, "{text:?}");
    }
}
