use configuration::ProductConfig;
use dictation_types::{AppResult, ErrorKind};
use platform_windows::PlatformConfig;
use serde_json::{Value, json};

const PRODUCT_FILE: &str = include_str!("../../../product.conf.json");

fn read(overrides: Value) -> AppResult<PlatformConfig> {
    let mut file: Value = serde_json::from_str(PRODUCT_FILE).expect("JSON");
    file["dictation"]["overrides"] = overrides;
    ProductConfig::from_json(&file.to_string())?.package()
}

#[test]
fn without_overrides_the_package_runs_with_the_values_it_ships() {
    let bundled = PlatformConfig::bundled().unwrap();
    assert_eq!(read(json!({})).unwrap(), bundled);
    assert_eq!(read(json!({ "platform-windows": {} })).unwrap(), bundled);
}

#[test]
fn an_override_replaces_the_value_it_names() {
    let config = read(json!({
        "platform-windows": {
            "hotkeys": { "hookHealthCheckIntervalMs": 1500 },
            "insertion": {
                "restoreQuietAfterReadMs": 350,
                "clipboardReadTimeoutMs": 2200,
                "clipboardTimeoutCopyWaitMs": 1800,
                "typingChunkCodeUnits": 32
            }
        }
    }))
    .unwrap();
    let bundled = PlatformConfig::bundled().unwrap();
    assert_eq!(config.hotkeys.hook_health_check_interval_ms, 1500);
    assert_eq!(
        config.hotkeys.hook_silent_before_probe_ms,
        bundled.hotkeys.hook_silent_before_probe_ms
    );
    assert_eq!(config.insertion.restore_quiet_after_read_ms, 350);
    assert_eq!(config.insertion.clipboard_read_timeout_ms, 2200);
    assert_eq!(config.insertion.clipboard_timeout_copy_wait_ms, 1800);
    assert_eq!(config.insertion.typing_chunk_code_units, 32);
    assert_eq!(
        config.insertion.restore_unread_timeout_ms,
        bundled.insertion.restore_unread_timeout_ms
    );
}

#[test]
fn an_override_the_package_does_not_have_or_cannot_run_with_is_refused() {
    let cases = [
        (
            "dictation.overrides.platform-windows.hotkeys.bogusIntervalMs",
            json!({ "platform-windows": { "hotkeys": { "bogusIntervalMs": 500 } } }),
        ),
        (
            "dictation.overrides.platform-windows.insertion.bogusWaitMs",
            json!({ "platform-windows": { "insertion": { "bogusWaitMs": 500 } } }),
        ),
        (
            "dictation.overrides.platform-windows",
            json!({ "platform-windows": { "hotkeys": { "hookProbeTimeoutMs": 0 } } }),
        ),
        (
            "dictation.overrides.platform-windows",
            json!({ "platform-windows": { "insertion": { "typingChunkCodeUnits": 1 } } }),
        ),
        (
            "dictation.overrides.platform-windows",
            json!({ "platform-windows": { "insertion": { "clipboardReadTimeoutMs": 0 } } }),
        ),
        (
            "dictation.overrides.platform-windows",
            json!({ "platform-windows": { "insertion": { "clipboardTimeoutCopyWaitMs": 0 } } }),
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
