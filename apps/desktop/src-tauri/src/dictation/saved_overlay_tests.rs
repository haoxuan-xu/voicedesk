use configuration::ProductConfig;

use super::*;

const PRODUCT_FILE: &str = include_str!("../../../../../product.conf.json");

fn test_configs() -> (ProductConfig, crate::InitialSettings) {
    let product = ProductConfig::from_json(PRODUCT_FILE).unwrap();
    let app_initial = crate::app_config().initial_settings;
    (product, app_initial)
}

#[test]
fn overlay_fields_and_immediate_unload_roundtrip_migrate_and_validate() {
    let (product, app_initial) = test_configs();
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

    let legacy: SavedDictation = serde_json::from_str(legacy_json).unwrap();
    assert_eq!(legacy.show_overlay, None);
    assert_eq!(legacy.overlay_position, None);
    let applied_legacy = legacy.apply(&product, &app_initial).unwrap();
    assert_eq!(applied_legacy.show_overlay, app_initial.show_overlay);
    assert_eq!(
        applied_legacy.overlay_position,
        app_initial.overlay_position.parse().unwrap()
    );

    let fresh =
        SavedDictation::for_new_user(&product, &app_initial, vec!["en".to_owned()]).unwrap();
    assert_eq!(fresh.show_overlay, Some(app_initial.show_overlay));
    assert_eq!(
        fresh.overlay_position.as_deref(),
        Some(app_initial.overlay_position.as_str())
    );
    assert_eq!(fresh.start_hidden, Some(app_initial.start_hidden));
    assert_eq!(fresh.launch_at_login, Some(app_initial.launch_at_login));
    assert_eq!(fresh.show_tray_icon, Some(app_initial.show_tray_icon));

    let mut customized = fresh;
    customized.show_overlay = Some(false);
    customized.overlay_position = Some("top".to_owned());
    customized.model_idle_unload_secs = Some(0);
    customized.start_hidden = Some(true);
    customized.show_tray_icon = Some(false);
    let json = serde_json::to_value(&customized).unwrap();
    assert_eq!(json["showOverlay"], serde_json::json!(false));
    assert_eq!(json["overlayPosition"], serde_json::json!("top"));
    assert_eq!(json["modelIdleUnloadSecs"], serde_json::json!(0));
    assert_eq!(json["startHidden"], serde_json::json!(true));
    assert_eq!(json["showTrayIcon"], serde_json::json!(false));

    let restored: SavedDictation = serde_json::from_value(json).unwrap();
    let applied = restored.apply(&product, &app_initial).unwrap();
    assert!(!applied.show_overlay);
    assert_eq!(applied.overlay_position, OverlayPosition::Top);
    assert_eq!(applied.settings.model_idle_unload_secs, Some(0));
    assert_eq!(restored.start_hidden, Some(true));
    assert_eq!(restored.show_tray_icon, Some(false));

    let mut invalid = restored;
    invalid.overlay_position = Some("center".to_owned());
    let err = invalid
        .apply(&product, &app_initial)
        .err()
        .expect("unknown overlay position must fail");
    assert_eq!(err.kind, dictation_types::ErrorKind::Validation);
}
