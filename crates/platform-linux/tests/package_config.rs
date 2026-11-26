use dictation_types::ErrorKind;
use platform_linux::{BUNDLED_CONFIG, PlatformConfig};
use serde_json::{Value, json};

fn changed(change: impl FnOnce(&mut Value)) -> String {
    let mut file: Value = serde_json::from_str(BUNDLED_CONFIG).unwrap();
    change(&mut file);
    file.to_string()
}

fn rejected(change: impl FnOnce(&mut Value)) -> String {
    let err = PlatformConfig::from_json(&changed(change)).expect_err("must be rejected");
    assert_eq!(err.kind, ErrorKind::Validation);
    err.to_string()
}

#[test]
fn the_bundled_file_loads() {
    let config = PlatformConfig::bundled().unwrap();
    assert!(config.x11.start_timeout_ms > 0);
    assert!(config.x11.grab_sync_timeout_ms > 0);
    assert!(config.x11.synthetic_key_suppression_ms > 0);
    assert!(config.wayland.portal_connect_timeout_ms > 0);
    assert!(config.wayland.portal_authorization_timeout_ms > 0);
    assert!(config.insertion.restore_quiet_after_read_ms > 0);
    assert!(config.insertion.restore_unread_timeout_ms > 0);
    assert!(config.insertion.restore_after_failed_paste_ms > 0);
    assert!(config.insertion.clipboard_start_timeout_ms > 0);
    assert!(config.insertion.clipboard_request_timeout_ms > 0);
    assert!(config.insertion.clipboard_incr_chunk_timeout_ms > 0);
    assert!(config.insertion.max_restore_target_bytes > 0);
    assert!(config.insertion.max_restore_total_bytes >= config.insertion.max_restore_target_bytes);
    assert!(config.secrets.dbus_timeout_ms > 0);
    assert!(config.secrets.prompt_timeout_ms > 0);
}

#[test]
fn missing_unknown_zero_and_wrongly_shaped_values_are_refused() {
    for key in [
        "startTimeoutMs",
        "grabSyncTimeoutMs",
        "syntheticKeySuppressionMs",
    ] {
        rejected(|f| {
            f["x11"].as_object_mut().unwrap().remove(key);
        });
        let msg = rejected(|f| f["x11"][key] = json!(0));
        assert!(msg.contains(key), "{msg}");
        rejected(|f| f["x11"][key] = json!(-1));
        rejected(|f| f["x11"][key] = json!("1000"));
    }

    for key in ["portalConnectTimeoutMs", "portalAuthorizationTimeoutMs"] {
        rejected(|f| {
            f["wayland"].as_object_mut().unwrap().remove(key);
        });
        let msg = rejected(|f| f["wayland"][key] = json!(0));
        assert!(msg.contains(key), "{msg}");
        rejected(|f| f["wayland"][key] = json!(-1));
        rejected(|f| f["wayland"][key] = json!("1000"));
    }

    rejected(|f| {
        f["wayland"]
            .as_object_mut()
            .unwrap()
            .remove("pasteModifierDelayMs");
    });
    assert!(
        PlatformConfig::from_json(&changed(|f| f["wayland"]["pasteModifierDelayMs"] = json!(0)))
            .is_ok(),
        "pasteModifierDelayMs must allow zero"
    );
    rejected(|f| f["wayland"]["pasteModifierDelayMs"] = json!(-1));
    rejected(|f| f["wayland"]["pasteModifierDelayMs"] = json!("10"));

    let positive_insertion_keys = [
        "restoreQuietAfterReadMs",
        "restoreUnreadTimeoutMs",
        "restoreAfterFailedPasteMs",
        "clipboardStartTimeoutMs",
        "clipboardRequestTimeoutMs",
        "clipboardIncrChunkTimeoutMs",
        "maxRestoreTargetBytes",
        "maxRestoreTotalBytes",
    ];
    for key in positive_insertion_keys {
        rejected(|f| {
            f["insertion"].as_object_mut().unwrap().remove(key);
        });
        let msg = rejected(|f| f["insertion"][key] = json!(0));
        assert!(msg.contains(key), "{msg}");
        rejected(|f| f["insertion"][key] = json!(-1));
        rejected(|f| f["insertion"][key] = json!("1000"));
    }

    let non_negative_insertion_keys = [
        "replaceKeyIntervalMs",
        "typingKeyIntervalMs",
        "keymapSyncDelayMs",
        "keymapRestoreDelayMs",
    ];
    for key in non_negative_insertion_keys {
        rejected(|f| {
            f["insertion"].as_object_mut().unwrap().remove(key);
        });
        assert!(
            PlatformConfig::from_json(&changed(|f| f["insertion"][key] = json!(0))).is_ok(),
            "{key} must allow zero"
        );
        rejected(|f| f["insertion"][key] = json!(-1));
        rejected(|f| f["insertion"][key] = json!("2"));
    }

    let msg = rejected(|f| {
        f["insertion"]["maxRestoreTargetBytes"] = json!(1024);
        f["insertion"]["maxRestoreTotalBytes"] = json!(512);
    });
    assert!(msg.contains("maxRestoreTotalBytes"), "{msg}");

    for key in ["dbusTimeoutMs", "promptTimeoutMs"] {
        rejected(|f| {
            f["secrets"].as_object_mut().unwrap().remove(key);
        });
        let msg = rejected(|f| f["secrets"][key] = json!(0));
        assert!(msg.contains(key), "{msg}");
        rejected(|f| f["secrets"][key] = json!(-1));
        rejected(|f| f["secrets"][key] = json!("1000"));
    }

    rejected(|f| f["x11"]["unknownTimeoutMs"] = json!(500));
    rejected(|f| f["wayland"]["unknownTimeoutMs"] = json!(500));
    rejected(|f| f["insertion"]["unknownKey"] = json!(100));
    rejected(|f| f["secrets"]["unknownKey"] = json!(100));
    rejected(|f| f["unknownGroup"] = json!({}));
    rejected(|f| f["x11"] = json!([5000, 2000]));
    rejected(|f| f["wayland"] = json!([3000, 120000, 10]));
    rejected(|f| f["insertion"] = json!([200, 8000, 500, 2]));
    rejected(|f| f["secrets"] = json!([5000, 120000]));
    assert_eq!(
        PlatformConfig::from_json("[]").unwrap_err().kind,
        ErrorKind::Validation
    );
}
