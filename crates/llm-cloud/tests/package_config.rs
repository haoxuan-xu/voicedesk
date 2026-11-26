use dictation_types::ErrorKind;
use llm_cloud::{BUNDLED_CONFIG, CloudLlmConfig};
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
    let err = CloudLlmConfig::from_json(&changed(change)).expect_err("must be rejected");
    assert_eq!(err.kind, ErrorKind::Validation);
    err.to_string()
}

#[test]
fn the_bundled_file_loads_and_is_valid() {
    let config = CloudLlmConfig::bundled().expect("the bundled configuration loads");
    config.validate().expect("valid");
    assert_eq!(config.connect_timeout_ms, 10_000);
    assert_eq!(config.read_timeout_ms, 15_000);
    assert_eq!(config.max_retries, 2);
    assert_eq!(config.retry_base_delay_ms, 250);
    assert_eq!(config.retry_max_delay_ms, 2_000);
    assert_eq!(config.probe_timeout_ms, 10_000);
}

#[test]
fn zero_retries_is_allowed_while_timeouts_and_retry_bounds_are_checked() {
    let no_retry = CloudLlmConfig::from_json(&changed(|f| {
        f["maxRetries"] = json!(0);
    }))
    .expect("zero retries is allowed");
    assert_eq!(no_retry.max_retries, 0);

    let equal_bounds = CloudLlmConfig::from_json(&changed(|f| {
        f["retryBaseDelayMs"] = json!(500);
        f["retryMaxDelayMs"] = json!(500);
    }))
    .expect("equal retry bounds are allowed");
    assert_eq!(equal_bounds.retry_base_delay_ms, 500);
    assert_eq!(equal_bounds.retry_max_delay_ms, 500);

    for key in [
        "connectTimeoutMs",
        "readTimeoutMs",
        "retryBaseDelayMs",
        "probeTimeoutMs",
    ] {
        let message = rejected(|f| f[key] = json!(0));
        assert!(message.contains(key), "{key}: {message}");
    }

    let message = rejected(|f| {
        f["retryBaseDelayMs"] = json!(500);
        f["retryMaxDelayMs"] = json!(499);
    });
    assert!(message.contains("retryMaxDelayMs"), "{message}");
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
    let message = rejected(|f| f["endpoint"] = json!("https://example.invalid/v1"));
    assert!(message.contains("endpoint"), "{message}");
    let message = rejected(|f| f["readtimeoutms"] = json!(5_000));
    assert!(message.contains("readtimeoutms"), "{message}");
}

#[test]
fn wrong_value_kinds_and_non_object_shapes_are_refused() {
    rejected(|f| f["connectTimeoutMs"] = json!("10000"));
    rejected(|f| f["readTimeoutMs"] = json!(-1));
    rejected(|f| f["maxRetries"] = Value::Null);
    rejected(|f| f["retryBaseDelayMs"] = json!(true));
    rejected(|f| f["retryMaxDelayMs"] = json!([2_000]));
    rejected(|f| f["probeTimeoutMs"] = json!("10000"));

    for raw in ["", "not json", "[]", "{}", "1200", "\"llm-cloud\""] {
        let err = CloudLlmConfig::from_json(raw).expect_err(raw);
        assert_eq!(err.kind, ErrorKind::Validation, "{raw:?}");
    }
}
