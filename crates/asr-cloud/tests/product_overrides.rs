use asr_cloud::CloudAsrConfig;
use configuration::ProductConfig;
use dictation_types::{AppResult, ErrorKind};
use serde_json::{Value, json};

const PRODUCT_FILE: &str = include_str!("../../../product.conf.json");

fn read(overrides: Value) -> AppResult<CloudAsrConfig> {
    let mut file: Value = serde_json::from_str(PRODUCT_FILE).expect("JSON");
    file["dictation"]["overrides"] = overrides;
    ProductConfig::from_json(&file.to_string())?.package()
}

#[test]
fn without_overrides_the_package_runs_with_the_values_it_ships() {
    let bundled = CloudAsrConfig::bundled().unwrap();
    assert_eq!(read(json!({})).unwrap(), bundled);
    assert_eq!(read(json!({ "asr-cloud": {} })).unwrap(), bundled);
}

#[test]
fn an_override_replaces_only_the_values_it_names() {
    let bundled = CloudAsrConfig::bundled().unwrap();
    let config = read(json!({
        "asr-cloud": { "trailingSilenceMs": 800, "finalizeTimeoutMs": 2500 }
    }))
    .unwrap();
    assert_eq!(config.trailing_silence_ms, 800);
    assert_eq!(config.finalize_timeout_ms, 2_500);
    assert_eq!(config.connect_timeout_ms, bundled.connect_timeout_ms);
    assert_eq!(config.audio_chunk_ms, bundled.audio_chunk_ms);
    assert_eq!(config.keepalive_interval_ms, bundled.keepalive_interval_ms);
    assert_eq!(
        config.default_hotword_weight,
        bundled.default_hotword_weight
    );
}

#[test]
fn an_override_the_package_does_not_have_or_cannot_run_with_is_refused() {
    let cases = [
        (
            "dictation.overrides.asr-cloud.endpoint",
            json!({ "asr-cloud": { "endpoint": "wss://example.invalid/ws" } }),
        ),
        (
            "dictation.overrides.asr-cloud",
            json!({ "asr-cloud": { "connectTimeoutMs": 0 } }),
        ),
        (
            "dictation.overrides.asr-cloud",
            json!({ "asr-cloud": { "finalizeTimeoutMs": 0 } }),
        ),
        (
            "dictation.overrides.asr-cloud",
            json!({ "asr-cloud": { "audioChunkMs": 0 } }),
        ),
        (
            "dictation.overrides.asr-cloud",
            json!({ "asr-cloud": { "keepaliveIntervalMs": 0 } }),
        ),
        (
            "dictation.overrides.asr-cloud",
            json!({ "asr-cloud": { "defaultHotwordWeight": 0 } }),
        ),
        (
            "dictation.overrides.asr-cloud",
            json!({ "asr-cloud": { "trailingSilenceMs": -100 } }),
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
