use asr_cloud::{BUNDLED_CONFIG, CloudAsrConfig};
use dictation_types::ErrorKind;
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
    let err = CloudAsrConfig::from_json(&changed(change)).expect_err("must be rejected");
    assert_eq!(err.kind, ErrorKind::Validation);
    err.to_string()
}

#[test]
fn the_bundled_file_loads_and_is_valid() {
    let config = CloudAsrConfig::bundled().expect("the bundled configuration loads");
    config.validate().expect("valid");
    assert_eq!(config.connect_timeout_ms, 10_000);
    assert_eq!(config.trailing_silence_ms, 1_200);
    assert_eq!(config.finalize_timeout_ms, 3_000);
    assert_eq!(config.audio_chunk_ms, 100);
    assert_eq!(config.keepalive_interval_ms, 4_000);
    assert_eq!(config.default_hotword_weight, 4);
}

#[test]
fn trailing_silence_may_be_zero_while_timeouts_and_intervals_must_be_positive() {
    let zero_silence = CloudAsrConfig::from_json(&changed(|f| {
        f["trailingSilenceMs"] = json!(0);
    }))
    .expect("zero trailing silence is allowed");
    assert_eq!(zero_silence.trailing_silence_ms, 0);

    for key in [
        "connectTimeoutMs",
        "finalizeTimeoutMs",
        "audioChunkMs",
        "keepaliveIntervalMs",
        "defaultHotwordWeight",
    ] {
        let message = rejected(|f| f[key] = json!(0));
        assert!(message.contains(key), "{key}: {message}");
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
}

#[test]
fn an_unknown_key_is_an_error_not_ignored() {
    let message = rejected(|f| f["retryCount"] = json!(3));
    assert!(message.contains("retryCount"), "{message}");
    let message = rejected(|f| f["connecttimeoutms"] = json!(5_000));
    assert!(message.contains("connecttimeoutms"), "{message}");
}

#[test]
fn wrong_value_kinds_and_non_object_shapes_are_refused() {
    rejected(|f| f["connectTimeoutMs"] = json!("10000"));
    rejected(|f| f["finalizeTimeoutMs"] = json!(-1));
    rejected(|f| f["trailingSilenceMs"] = Value::Null);
    rejected(|f| f["audioChunkMs"] = json!(true));
    rejected(|f| f["keepaliveIntervalMs"] = json!([10_000]));
    rejected(|f| f["defaultHotwordWeight"] = json!("4"));

    for raw in ["", "not json", "[]", "{}", "1200", "\"asr-cloud\""] {
        let err = CloudAsrConfig::from_json(raw).expect_err(raw);
        assert_eq!(err.kind, ErrorKind::Validation, "{raw:?}");
    }
}
