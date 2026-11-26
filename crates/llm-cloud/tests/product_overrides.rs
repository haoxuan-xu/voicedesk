use configuration::ProductConfig;
use dictation_types::{AppResult, ErrorKind};
use llm_cloud::CloudLlmConfig;
use serde_json::{Value, json};

const PRODUCT_FILE: &str = include_str!("../../../product.conf.json");

fn read(overrides: Value) -> AppResult<CloudLlmConfig> {
    let mut file: Value = serde_json::from_str(PRODUCT_FILE).expect("JSON");
    file["dictation"]["overrides"] = overrides;
    ProductConfig::from_json(&file.to_string())?.package()
}

#[test]
fn without_overrides_the_package_runs_with_the_values_it_ships() {
    let bundled = CloudLlmConfig::bundled().unwrap();
    assert_eq!(read(json!({})).unwrap(), bundled);
    assert_eq!(read(json!({ "llm-cloud": {} })).unwrap(), bundled);
}

#[test]
fn an_override_replaces_only_the_values_it_names() {
    let bundled = CloudLlmConfig::bundled().unwrap();
    let config = read(json!({
        "llm-cloud": { "readTimeoutMs": 8000, "maxRetries": 1 }
    }))
    .unwrap();
    assert_eq!(config.read_timeout_ms, 8_000);
    assert_eq!(config.max_retries, 1);
    assert_eq!(config.connect_timeout_ms, bundled.connect_timeout_ms);
    assert_eq!(config.retry_base_delay_ms, bundled.retry_base_delay_ms);
    assert_eq!(config.retry_max_delay_ms, bundled.retry_max_delay_ms);
}

#[test]
fn an_override_the_package_does_not_have_or_cannot_run_with_is_refused() {
    let cases = [
        (
            "dictation.overrides.llm-cloud.model",
            json!({ "llm-cloud": { "model": "some-model" } }),
        ),
        (
            "dictation.overrides.llm-cloud",
            json!({ "llm-cloud": { "connectTimeoutMs": 0 } }),
        ),
        (
            "dictation.overrides.llm-cloud",
            json!({ "llm-cloud": { "readTimeoutMs": 0 } }),
        ),
        (
            "dictation.overrides.llm-cloud",
            json!({ "llm-cloud": { "retryBaseDelayMs": 0 } }),
        ),
        (
            "dictation.overrides.llm-cloud",
            json!({ "llm-cloud": { "retryBaseDelayMs": 1000, "retryMaxDelayMs": 500 } }),
        ),
        (
            "dictation.overrides.llm-cloud",
            json!({ "llm-cloud": { "maxRetries": -1 } }),
        ),
    ];
    for (place, overrides) in cases {
        match read(overrides.clone()) {
            Ok(_) => panic!("the overrides {overrides} were accepted"),
            Err(err) => {
                assert_eq!(err.kind, ErrorKind::Validation, "{overrides}: {err}");
                assert!(err.message.contains(place), "{overrides}: {err}");
            }
        }
    }
}
