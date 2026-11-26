use dictation_types::ErrorKind;
use platform_windows::{BUNDLED_CONFIG, PlatformConfig};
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
    let hotkeys = config.hotkeys;
    assert!(hotkeys.hook_health_check_interval_ms > 0);
    assert!(hotkeys.hook_silent_before_probe_ms > 0);
    assert!(hotkeys.hook_probe_timeout_ms > 0);
    assert!(hotkeys.hook_missed_probes_before_stopped > 0);

    let insertion = config.insertion;
    assert!(insertion.restore_quiet_after_read_ms > 0);
    assert!(insertion.restore_unread_timeout_ms > 0);
    assert!(insertion.restore_after_failed_paste_ms > 0);
    assert!(insertion.clipboard_open_attempts > 0);
    assert!(insertion.clipboard_read_timeout_ms > 0);
    assert!(insertion.clipboard_timeout_copy_wait_ms > 0);
    assert!(insertion.typing_chunk_code_units >= 2);
}

#[test]
fn missing_unknown_and_wrongly_shaped_values_are_refused() {
    for key in [
        "hookHealthCheckIntervalMs",
        "hookSilentBeforeProbeMs",
        "hookProbeTimeoutMs",
        "hookMissedProbesBeforeStopped",
    ] {
        rejected(|f| {
            f["hotkeys"].as_object_mut().unwrap().remove(key);
        });
        let message = rejected(|f| f["hotkeys"][key] = json!(0));
        assert!(message.contains(key), "{message}");
        rejected(|f| f["hotkeys"][key] = json!(-1));
        rejected(|f| f["hotkeys"][key] = json!("1000"));
    }

    for key in [
        "restoreQuietAfterReadMs",
        "restoreUnreadTimeoutMs",
        "restoreAfterFailedPasteMs",
        "clipboardOpenAttempts",
        "clipboardReadTimeoutMs",
        "clipboardTimeoutCopyWaitMs",
    ] {
        rejected(|f| {
            f["insertion"].as_object_mut().unwrap().remove(key);
        });
        let message = rejected(|f| f["insertion"][key] = json!(0));
        assert!(message.contains(key), "{message}");
        rejected(|f| f["insertion"][key] = json!(-1));
        rejected(|f| f["insertion"][key] = json!("100"));
    }

    for key in ["replaceKeyIntervalMs", "clipboardOpenRetryIntervalMs"] {
        rejected(|f| {
            f["insertion"].as_object_mut().unwrap().remove(key);
        });
        let loaded = PlatformConfig::from_json(&changed(|f| f["insertion"][key] = json!(0)))
            .expect("zero interval must be accepted");
        if key == "replaceKeyIntervalMs" {
            assert_eq!(loaded.insertion.replace_key_interval_ms, 0);
        } else {
            assert_eq!(loaded.insertion.clipboard_open_retry_interval_ms, 0);
        }
        rejected(|f| f["insertion"][key] = json!(-1));
        rejected(|f| f["insertion"][key] = json!("0"));
    }

    rejected(|f| {
        f["insertion"]
            .as_object_mut()
            .unwrap()
            .remove("typingChunkCodeUnits");
    });
    for bad in [0, 1] {
        let message = rejected(|f| f["insertion"]["typingChunkCodeUnits"] = json!(bad));
        assert!(message.contains("typingChunkCodeUnits"), "{message}");
    }
    let loaded = PlatformConfig::from_json(&changed(|f| {
        f["insertion"]["typingChunkCodeUnits"] = json!(2)
    }))
    .unwrap();
    assert_eq!(loaded.insertion.typing_chunk_code_units, 2);

    rejected(|f| f["hotkeys"]["unknownSetting"] = json!(10));
    rejected(|f| f["insertion"]["unknownSetting"] = json!(10));
    rejected(|f| f["unknownGroup"] = json!({}));
    rejected(|f| f["hotkeys"] = json!([2000, 5000, 1000, 2]));
    rejected(|f| f["insertion"] = json!([200, 8000, 500, 2, 10, 10, 1500, 1000, 64]));
    assert_eq!(
        PlatformConfig::from_json("[]").unwrap_err().kind,
        ErrorKind::Validation
    );
}
