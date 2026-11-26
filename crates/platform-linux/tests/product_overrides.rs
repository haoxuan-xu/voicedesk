use configuration::ProductConfig;
use dictation_types::ErrorKind;
use platform_linux::PlatformConfig;
use serde_json::{Value, json};

const PRODUCT_FILE: &str = include_str!("../../../product.conf.json");

fn read(overrides: Value) -> dictation_types::AppResult<PlatformConfig> {
    let mut product: Value = serde_json::from_str(PRODUCT_FILE).unwrap();
    product["dictation"]["overrides"] = overrides;
    ProductConfig::from_json(&product.to_string())?.package::<PlatformConfig>()
}

#[test]
fn product_overrides_adjust_x11_and_insertion_timings_and_reject_invalid_values() {
    let bundled = PlatformConfig::bundled().unwrap();
    assert_eq!(read(json!({})).unwrap(), bundled);
    assert_eq!(read(json!({ "platform-linux": {} })).unwrap(), bundled);

    let tuned = read(json!({
        "platform-linux": {
            "x11": {
                "grabSyncTimeoutMs": 750,
                "syntheticKeySuppressionMs": 150
            },
            "wayland": {
                "portalConnectTimeoutMs": 1500,
                "pasteModifierDelayMs": 0
            },
            "insertion": {
                "restoreQuietAfterReadMs": 350,
                "replaceKeyIntervalMs": 0
            },
            "secrets": {
                "dbusTimeoutMs": 2500
            }
        }
    }))
    .unwrap();
    assert_eq!(tuned.x11.grab_sync_timeout_ms, 750);
    assert_eq!(tuned.x11.synthetic_key_suppression_ms, 150);
    assert_eq!(tuned.x11.start_timeout_ms, bundled.x11.start_timeout_ms);
    assert_eq!(tuned.wayland.portal_connect_timeout_ms, 1500);
    assert_eq!(
        tuned.wayland.portal_authorization_timeout_ms,
        bundled.wayland.portal_authorization_timeout_ms
    );
    assert_eq!(tuned.wayland.paste_modifier_delay_ms, 0);
    assert_eq!(tuned.insertion.restore_quiet_after_read_ms, 350);
    assert_eq!(tuned.insertion.replace_key_interval_ms, 0);
    assert_eq!(
        tuned.insertion.restore_unread_timeout_ms,
        bundled.insertion.restore_unread_timeout_ms
    );
    assert_eq!(tuned.secrets.dbus_timeout_ms, 2500);
    assert_eq!(
        tuned.secrets.prompt_timeout_ms,
        bundled.secrets.prompt_timeout_ms
    );

    let err = read(json!({
        "platform-linux": { "secrets": { "promptTimeoutMs": 0 } }
    }))
    .expect_err("zero secrets prompt timeout must fail");
    assert_eq!(err.kind, ErrorKind::Validation);

    let err = read(json!({
        "platform-linux": { "wayland": { "portalConnectTimeoutMs": 0 } }
    }))
    .expect_err("zero wayland timeout must fail");
    assert_eq!(err.kind, ErrorKind::Validation);

    let err = read(json!({
        "platform-linux": { "x11": { "syntheticKeySuppressionMs": 0 } }
    }))
    .expect_err("zero synthetic key suppression window must fail");
    assert_eq!(err.kind, ErrorKind::Validation);

    let err = read(json!({
        "platform-linux": { "x11": { "startTimeoutMs": 0 } }
    }))
    .expect_err("zero timeout must fail");
    assert_eq!(err.kind, ErrorKind::Validation);

    let err = read(json!({
        "platform-linux": { "insertion": { "restoreQuietAfterReadMs": 0 } }
    }))
    .expect_err("zero paste wait must fail");
    assert_eq!(err.kind, ErrorKind::Validation);

    let err = read(json!({
        "platform-linux": { "x11": { "unknownKey": 1 } }
    }))
    .expect_err("unknown key must fail");
    assert_eq!(err.kind, ErrorKind::Validation);
}
