use configuration::{DesktopPlatform, ProductConfig};

use super::super::PRODUCT_FILE;
use super::super::key_capture::{
    finish_recording, set_user_shortcuts_paused, tests::start_test_runtime,
};
use super::super::saved::SavedDictation;

#[test]
fn app_behavior_fields_default_for_new_and_legacy_settings_and_roundtrip() {
    let product = ProductConfig::from_json(PRODUCT_FILE).unwrap();
    let app_initial = crate::app_config().initial_settings;
    assert!(!app_initial.start_hidden);
    assert!(!app_initial.launch_at_login);
    assert!(app_initial.show_tray_icon);

    let new_user =
        SavedDictation::for_new_user(&product, &app_initial, vec!["en".to_owned()]).unwrap();
    assert_eq!(new_user.start_hidden, Some(false));
    assert_eq!(new_user.launch_at_login, Some(false));
    assert_eq!(new_user.show_tray_icon, Some(true));

    let legacy_json = r#"{
        "languages": ["en"],
        "microphone": null,
        "insertMethod": "paste-with-clipboard-restore",
        "pasteRestoreWaits": {
            "quietAfterReadMs": null,
            "unreadTimeoutMs": null,
            "afterFailedPasteMs": null
        },
        "modelIdleUnloadSecs": 300,
        "hotkeys": [],
        "removeFillers": true,
        "customFillers": []
    }"#;
    let mut legacy: SavedDictation = serde_json::from_str(legacy_json).unwrap();
    assert_eq!(legacy.start_hidden, None);
    assert_eq!(legacy.launch_at_login, None);
    assert_eq!(legacy.show_tray_icon, None);

    legacy.fill_missing_defaults(&product, DesktopPlatform::current());
    assert_eq!(legacy.start_hidden, Some(false));
    assert_eq!(legacy.launch_at_login, Some(false));
    assert_eq!(legacy.show_tray_icon, Some(true));

    legacy.start_hidden = Some(true);
    legacy.launch_at_login = Some(true);
    legacy.show_tray_icon = Some(false);
    let json = serde_json::to_value(&legacy).unwrap();
    assert_eq!(json["startHidden"], serde_json::json!(true));
    assert_eq!(json["launchAtLogin"], serde_json::json!(true));
    assert_eq!(json["showTrayIcon"], serde_json::json!(false));

    let roundtripped: SavedDictation = serde_json::from_value(json).unwrap();
    assert_eq!(roundtripped.start_hidden, Some(true));
    assert_eq!(roundtripped.launch_at_login, Some(true));
    assert_eq!(roundtripped.show_tray_icon, Some(false));
}

#[test]
fn user_paused_shortcuts_releases_globe_and_stays_paused_across_shortcut_recording() {
    let harness = start_test_runtime("user-paused", false);
    harness.recording_globe.sync_bindings(true, harness.globe());
    assert!(harness.hotkeys.is_listening());
    assert!(harness.globe.is_held());

    set_user_shortcuts_paused(
        &harness.runtime,
        &harness.recording_globe,
        harness.globe(),
        true,
    )
    .unwrap();
    assert!(harness.recording_globe.is_user_paused());
    assert!(!harness.hotkeys.is_listening());
    assert!(!harness.globe.is_held());

    harness.begin_recording(Box::new(|_| {})).unwrap();
    assert!(harness.globe.is_held());

    finish_recording(&harness.runtime, &harness.recording_globe, harness.globe()).unwrap();
    assert!(!harness.recording_globe.is_recording());
    assert!(harness.recording_globe.is_user_paused());
    assert!(!harness.hotkeys.is_listening());
    assert!(!harness.globe.is_held());

    set_user_shortcuts_paused(
        &harness.runtime,
        &harness.recording_globe,
        harness.globe(),
        false,
    )
    .unwrap();
    assert!(!harness.recording_globe.is_user_paused());
    assert!(harness.hotkeys.is_listening());
    assert!(harness.globe.is_held());
}
