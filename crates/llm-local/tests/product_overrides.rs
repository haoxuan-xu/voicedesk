use configuration::ProductConfig;
use dictation_types::{AppResult, ErrorKind};
use llm_local::LlmLocalConfig;
use serde_json::{Value, json};

const PRODUCT_FILE: &str = include_str!("../../../product.conf.json");

fn read(overrides: Value, layers: &[&str]) -> AppResult<LlmLocalConfig> {
    let mut file: Value = serde_json::from_str(PRODUCT_FILE).expect("JSON");
    file["dictation"]["overrides"] = overrides;
    ProductConfig::from_layers(&file.to_string(), layers)?.package()
}

#[test]
fn without_overrides_the_package_runs_with_the_values_it_ships() {
    let bundled = LlmLocalConfig::bundled().unwrap();
    assert_eq!(read(json!({}), &[]).unwrap(), bundled);
    assert_eq!(read(json!({ "llm-local": {} }), &[]).unwrap(), bundled);
}

#[test]
fn an_override_replaces_only_the_values_it_names() {
    let bundled = LlmLocalConfig::bundled().unwrap();

    let config = read(json!({ "llm-local": { "handshakeTimeoutMs": 1200 } }), &[]).unwrap();
    assert_eq!(
        config,
        LlmLocalConfig {
            handshake_timeout_ms: 1200,
            ..bundled.clone()
        }
    );

    let config = read(
        json!({ "llm-local": { "availabilityTimeoutMs": 800, "loadTimeoutMs": 45000, "idleTimeoutMs": 4500 } }),
        &[],
    )
    .unwrap();
    assert_eq!(
        config,
        LlmLocalConfig {
            availability_timeout_ms: 800,
            load_timeout_ms: 45000,
            idle_timeout_ms: 4500,
            ..bundled
        }
    );
}

#[test]
fn later_layers_override_only_what_they_name() {
    let later = json!({ "llm-local": { "idleTimeoutMs": 9000 } }).to_string();
    let config = read(
        json!({ "llm-local": { "handshakeTimeoutMs": 2000 } }),
        &[&later],
    )
    .unwrap();
    let bundled = LlmLocalConfig::bundled().unwrap();
    assert_eq!(config.handshake_timeout_ms, 2000);
    assert_eq!(
        config.availability_timeout_ms,
        bundled.availability_timeout_ms
    );
    assert_eq!(config.idle_timeout_ms, 9000);
}

#[test]
fn unknown_or_invalid_overrides_are_refused() {
    let cases = [
        (
            "dictation.overrides.llm-local.modelId",
            json!({ "llm-local": { "modelId": "default" } }),
        ),
        (
            "dictation.overrides.llm-local.idleTimeoutMs",
            json!({ "llm-local": { "idleTimeoutMs": "fast" } }),
        ),
        (
            "dictation.overrides.llm-local",
            json!({ "llm-local": { "handshakeTimeoutMs": 0 } }),
        ),
        (
            "dictation.overrides.llm-local",
            json!({ "llm-local": { "availabilityTimeoutMs": 0 } }),
        ),
        (
            "dictation.overrides.llm-local",
            json!({ "llm-local": { "idleTimeoutMs": 0 } }),
        ),
        (
            "dictation.overrides.llm-local",
            json!({ "llm-local": { "idleTimeoutMs": -100 } }),
        ),
    ];
    for (place, overrides) in cases {
        match read(overrides.clone(), &[]) {
            Ok(_) => panic!("the overrides {overrides} were accepted"),
            Err(err) => {
                assert_eq!(err.kind, ErrorKind::Validation, "{overrides}: {err}");
                assert!(err.message.contains(place), "{overrides}: {err}");
            }
        }
    }
}
