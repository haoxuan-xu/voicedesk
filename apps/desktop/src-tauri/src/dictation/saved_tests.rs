use dictation_types::{ModeId, ModelId, ModelKind, OutputTiming, RecordingSource};
use model_store::ModelCatalog;

use super::*;
use crate::dictation::cloud_asr::migration::migrate_legacy_asr_settings;

const PRODUCT_FILE: &str = include_str!("../../../../../product.conf.json");

fn test_configs() -> (ProductConfig, crate::InitialSettings) {
    let product = ProductConfig::from_json(PRODUCT_FILE).unwrap();
    let app_initial = crate::app_config().initial_settings;
    (product, app_initial)
}

#[test]
fn legacy_settings_without_correction_or_fallback_fields_load_cleanly() {
    let (product, app_initial) = test_configs();
    let legacy_json = r#"{
        "languages": ["zh", "en"],
        "model": "qwen3-asr-0.6b-int8",
        "microphone": null,
        "insertMethod": "paste-with-clipboard-restore",
        "outputTiming": "at-the-end",
        "chineseScript": null,
        "pasteRestoreWaits": {
            "quietAfterReadMs": null,
            "unreadTimeoutMs": null,
            "afterFailedPasteMs": null
        },
        "modelIdleUnloadSecs": 300,
        "hotkeys": [
            {"id": "dictate", "modifiers": ["fn"], "key": null, "triggerMode": "toggle-on-press"}
        ],
        "removeFillers": true,
        "customFillers": [],
        "shortcutSharedNotice": true
    }"#;

    let mut saved: SavedDictation = serde_json::from_str(legacy_json).unwrap();
    assert!(saved.fallback_models.is_empty());
    assert!(!saved.correction_enabled);
    assert_eq!(saved.correction_prompt, None);
    assert_eq!(saved.llm_model, None);
    assert_eq!(saved.learning_enabled, None);

    let catalog = ModelCatalog::from_json(crate::dictation::CATALOG_FILE).unwrap();
    assert!(migrate_legacy_asr_settings(&mut saved, &catalog));
    let applied = saved.apply(&product, &app_initial).unwrap();
    assert_eq!(applied.learning_enabled, app_initial.learning_enabled);
    assert_eq!(
        applied.settings.asr_model_order(),
        vec![ModelId::new("qwen3-asr-0.6b-int8")]
    );
    assert!(applied.settings.asr_fallback_model_ids.is_empty());
    assert_eq!(applied.settings.llm_model_id, None);
    assert_eq!(applied.correction_prompt, None);
    assert_eq!(applied.correction_dictionary_template, None);

    saved.correction_enabled = true;
    let enabled = saved.apply(&product, &app_initial).unwrap();
    assert_eq!(
        enabled.correction_prompt.as_deref(),
        Some(app_initial.correction_prompt.as_str())
    );
    assert_eq!(
        enabled.correction_dictionary_template.as_deref(),
        Some(app_initial.correction_dictionary_template.as_str())
    );
}

#[test]
fn new_user_settings_start_with_correction_off_no_engine_no_model_no_fallbacks_and_product_prompt()
{
    let (product, app_initial) = test_configs();
    let saved =
        SavedDictation::for_new_user(&product, &app_initial, vec!["en".to_owned()]).unwrap();

    assert_eq!(saved.engine, None);
    assert_eq!(saved.local_model, None);
    assert_eq!(saved.cloud_asr, None);
    assert!(saved.cloud_asr_providers.is_empty());
    assert!(saved.fallbacks.is_empty());
    assert!(saved.fallback_engines.is_empty());
    assert_eq!(saved.model, None);
    assert!(saved.fallback_models.is_empty());
    let fresh_json = serde_json::to_value(&saved).unwrap();
    assert_eq!(fresh_json["fallbacks"], serde_json::json!([]));
    assert!(fresh_json.get("fallbackEngines").is_none());
    assert!(!saved.correction_enabled);
    assert_eq!(saved.llm_model, None);
    assert_eq!(saved.learning_enabled, Some(app_initial.learning_enabled));
    assert_eq!(saved.correction_prompt, None);
    let mut toggled = saved.clone();
    toggled.learning_enabled = Some(!app_initial.learning_enabled);
    let toggled_json = serde_json::to_value(&toggled).unwrap();
    let restored: SavedDictation = serde_json::from_value(toggled_json).unwrap();
    assert_eq!(
        restored
            .apply(&product, &app_initial)
            .unwrap()
            .learning_enabled,
        !app_initial.learning_enabled
    );
    assert!(!app_initial.correction_prompt.trim().is_empty());

    let expected_hotkeys = product.initial_settings.hotkeys.for_current_platform();
    assert!(!expected_hotkeys.is_empty());
    let saved_bindings: Vec<HotkeyBinding> = saved
        .hotkeys
        .iter()
        .map(SavedHotkey::binding)
        .collect::<AppResult<_>>()
        .unwrap();
    assert_eq!(saved_bindings.as_slice(), expected_hotkeys);

    let applied = saved.apply(&product, &app_initial).unwrap();
    assert!(applied.settings.asr_model_order().is_empty());
    assert!(applied.cloud_asrs.is_empty());
    assert_eq!(applied.settings.llm_model_id, None);
    assert_eq!(applied.correction_prompt, None);
    assert_eq!(applied.paste_restore_waits, PasteRestoreWaits::default());
    let expected_applied_hotkeys: Vec<HotkeyBinding> = expected_hotkeys
        .iter()
        .cloned()
        .map(|binding| match binding.id.as_str() {
            TRANSLATE_SHORTCUT_ID => binding.with_mode(ModeId::new(TRANSLATE_MODE_ID)),
            ASK_SHORTCUT_ID => binding.with_mode(ModeId::new(ASK_MODE_ID)),
            _ => binding,
        })
        .collect();
    assert_eq!(applied.settings.hotkeys, expected_applied_hotkeys);

    let wayland = SavedDictation::for_new_user_on(
        &product,
        &app_initial,
        DesktopPlatform::LinuxWayland,
        vec!["en".to_owned()],
    )
    .unwrap();
    let wayland_bindings: Vec<HotkeyBinding> = wayland
        .hotkeys
        .iter()
        .map(SavedHotkey::binding)
        .collect::<AppResult<_>>()
        .unwrap();
    assert_eq!(
        wayland_bindings.as_slice(),
        product
            .initial_settings
            .hotkeys
            .for_platform(DesktopPlatform::LinuxWayland)
    );
    assert!(
        wayland_bindings.iter().all(|b| b.key.is_some()),
        "Wayland initial hotkeys must include a main key"
    );
}

#[test]
fn engine_and_fallbacks_roundtrip_allow_same_engine_models_and_deduplicate_exact_matches() {
    let (product, app_initial) = test_configs();
    let catalog = ModelCatalog::from_json(crate::dictation::CATALOG_FILE).unwrap();
    let provider = catalog
        .cloud_asr_providers()
        .iter()
        .find(|p| p.endpoint.is_some())
        .unwrap();
    let regional = catalog
        .cloud_asr_providers()
        .iter()
        .find(|p| p.regions.len() >= 2)
        .unwrap();
    let locals: Vec<_> = catalog
        .entries()
        .iter()
        .filter(|e| e.kind == ModelKind::Asr && !e.provided_by_system)
        .collect();
    assert!(
        locals.len() >= 2,
        "shipped catalog must have >= 2 local ASR models"
    );
    let system = catalog
        .entries()
        .iter()
        .find(|e| e.kind == ModelKind::Asr && e.provided_by_system)
        .unwrap();

    let mut saved =
        SavedDictation::for_new_user(&product, &app_initial, vec!["en".to_owned()]).unwrap();
    saved.engine = Some("local".to_owned());
    saved.local_model = Some(locals[0].id.as_str().to_owned());
    saved.fallbacks = vec![
        SavedFallback::Local {
            model_id: locals[0].id.as_str().to_owned(),
        },
        SavedFallback::Local {
            model_id: locals[1].id.as_str().to_owned(),
        },
        SavedFallback::Local {
            model_id: locals[1].id.as_str().to_owned(),
        },
        SavedFallback::Cloud {
            provider: provider.id.as_str().to_owned(),
            model: "custom-stream".to_owned(),
            region: None,
            endpoint: provider.endpoint.clone(),
        },
        SavedFallback::Cloud {
            provider: provider.id.as_str().to_owned(),
            model: "custom-stream".to_owned(),
            region: None,
            endpoint: None,
        },
        SavedFallback::Cloud {
            provider: regional.id.as_str().to_owned(),
            model: regional.preset_models[0].clone(),
            region: Some(regional.regions[0].id.clone()),
            endpoint: Some(regional.regions[0].endpoint.clone()),
        },
        SavedFallback::Cloud {
            provider: regional.id.as_str().to_owned(),
            model: regional.preset_models[0].clone(),
            region: Some(regional.regions[1].id.clone()),
            endpoint: Some(regional.regions[1].endpoint.clone()),
        },
        SavedFallback::System,
        SavedFallback::System,
    ];

    let json = serde_json::to_value(&saved).unwrap();
    assert_eq!(json["engine"], serde_json::json!("local"));
    assert_eq!(json["localModel"], serde_json::json!(locals[0].id.as_str()));
    assert!(json.get("fallbackEngines").is_none());
    assert_eq!(
        json["fallbacks"][1],
        serde_json::json!({ "engine": "local", "modelId": locals[1].id.as_str() })
    );
    assert_eq!(
        json["fallbacks"][7],
        serde_json::json!({ "engine": "system" })
    );

    let restored: SavedDictation = serde_json::from_value(json).unwrap();
    let applied = restored
        .apply_on_catalog(&product, &app_initial, DesktopPlatform::Macos, &catalog)
        .unwrap();

    let expected_cloud_1 = provider
        .to_model_descriptor("custom-stream", None, provider.endpoint.as_deref())
        .unwrap();
    let expected_regional_0 = regional
        .to_model_descriptor(
            &regional.preset_models[0],
            Some(&regional.regions[0].id),
            None,
        )
        .unwrap();
    let expected_regional_1 = regional
        .to_model_descriptor(
            &regional.preset_models[0],
            Some(&regional.regions[1].id),
            None,
        )
        .unwrap();
    assert_eq!(applied.cloud_asrs.len(), 3);
    assert_eq!(
        applied.settings.asr_model_order(),
        vec![
            locals[0].id.clone(),
            locals[1].id.clone(),
            expected_cloud_1.id,
            expected_regional_0.id,
            expected_regional_1.id,
            system.id.clone(),
        ]
    );

    let mut unconfigured_primary = restored;
    unconfigured_primary.engine = Some("local".to_owned());
    unconfigured_primary.local_model = None;
    unconfigured_primary.fallbacks = vec![SavedFallback::System];
    let applied_missing = unconfigured_primary
        .apply_on_catalog(&product, &app_initial, DesktopPlatform::Macos, &catalog)
        .unwrap();
    assert!(applied_missing.settings.asr_model_order().is_empty());

    let mut invalid = unconfigured_primary;
    invalid.engine = Some("other".to_owned());
    assert_eq!(
        invalid.apply(&product, &app_initial).err().unwrap().kind,
        dictation_types::ErrorKind::Validation
    );
}

#[test]
fn paste_restore_waits_apply_as_platform_independent_waits() {
    let (product, app_initial) = test_configs();
    let mut saved =
        SavedDictation::for_new_user(&product, &app_initial, vec!["en".to_owned()]).unwrap();
    saved.paste_restore_waits = SavedWaits {
        quiet_after_read_ms: Some(1),
        unread_timeout_ms: None,
        after_failed_paste_ms: Some(2),
    };
    let applied = saved.apply(&product, &app_initial).unwrap();
    let expected = PasteRestoreWaits {
        quiet_after_read_ms: Some(1),
        unread_timeout_ms: None,
        after_failed_paste_ms: Some(2),
    };
    assert_eq!(applied.paste_restore_waits, expected);
    assert_eq!(applied.settings.paste_restore_waits, expected);
}

#[test]
fn correction_fields_roundtrip_through_json_and_apply_to_runtime() {
    let (product, app_initial) = test_configs();
    let mut saved =
        SavedDictation::for_new_user(&product, &app_initial, vec!["ja".to_owned()]).unwrap();
    saved.correction_enabled = true;
    saved.correction_prompt = Some("Fix typos only.".to_owned());
    saved.llm_model = Some("system-llm".to_owned());

    let json = serde_json::to_value(&saved).unwrap();
    assert_eq!(json["correctionEnabled"], serde_json::json!(true));
    assert_eq!(
        json["correctionPrompt"],
        serde_json::json!("Fix typos only.")
    );
    assert_eq!(json["llmModel"], serde_json::json!("system-llm"));

    let restored: SavedDictation = serde_json::from_value(json).unwrap();
    assert!(restored.correction_enabled);
    assert_eq!(
        restored.correction_prompt.as_deref(),
        Some("Fix typos only.")
    );
    assert_eq!(restored.llm_model.as_deref(), Some("system-llm"));

    let applied = restored.apply(&product, &app_initial).unwrap();
    assert_eq!(
        applied.settings.llm_model_id,
        Some(ModelId::new("system-llm"))
    );
    assert_eq!(
        applied.correction_prompt.as_deref(),
        Some("Fix typos only.")
    );

    let mut edge = restored;
    edge.llm_model = Some("   ".to_owned());
    edge.correction_prompt = Some(String::new());
    let edge_applied = edge.apply(&product, &app_initial).unwrap();
    assert_eq!(edge_applied.settings.llm_model_id, None);
    assert_eq!(edge_applied.correction_prompt.as_deref(), Some(""));
}

#[test]
fn output_timing_reads_legacy_missing_and_existing_values_as_well_as_live() {
    let (product, app_initial) = test_configs();
    let initial_timing = product.initial_settings.output_timing;

    let without_timing_json = r#"{
        "languages": ["en"],
        "model": null,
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
    let without_timing: SavedDictation = serde_json::from_str(without_timing_json).unwrap();
    assert_eq!(without_timing.output_timing, None);
    let applied = without_timing.apply(&product, &app_initial).unwrap();
    assert_eq!(applied.settings.output_timing, Some(initial_timing));

    for (raw, expected) in [
        ("at-the-end", OutputTiming::AtTheEnd),
        ("while-speaking", OutputTiming::WhileSpeaking),
        ("live", OutputTiming::Live),
    ] {
        let mut saved = without_timing.clone();
        saved.output_timing = Some(raw.to_owned());
        let json = serde_json::to_value(&saved).unwrap();
        assert_eq!(json["outputTiming"], serde_json::json!(raw));
        let restored: SavedDictation = serde_json::from_value(json).unwrap();
        let applied = restored.apply(&product, &app_initial).unwrap();
        assert_eq!(applied.settings.output_timing, Some(expected), "{raw}");
    }

    let mut unknown = without_timing;
    unknown.output_timing = Some("instant".to_owned());
    let err = unknown
        .apply(&product, &app_initial)
        .err()
        .expect("unknown output timing must fail");
    assert_eq!(err.kind, dictation_types::ErrorKind::Validation);
}

#[test]
fn recording_source_reads_legacy_missing_initial_and_new_values() {
    let (product, app_initial) = test_configs();
    assert_eq!(
        product.initial_settings.recording_source,
        RecordingSource::Microphone
    );

    let new_user =
        SavedDictation::for_new_user(&product, &app_initial, vec!["en".to_owned()]).unwrap();
    assert_eq!(new_user.recording_source.as_deref(), Some("microphone"));
    let applied_new = new_user.apply(&product, &app_initial).unwrap();
    assert_eq!(
        applied_new.settings.recording_source,
        Some(RecordingSource::Microphone)
    );

    let legacy_json = r#"{
        "languages": ["en"],
        "model": null,
        "microphone": "usb-mic",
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
    assert_eq!(legacy.recording_source, None);
    let applied_legacy = legacy.apply(&product, &app_initial).unwrap();
    assert_eq!(
        applied_legacy.settings.recording_source,
        Some(RecordingSource::Microphone)
    );

    for (raw, expected) in [
        ("microphone", RecordingSource::Microphone),
        ("system-audio", RecordingSource::SystemAudio),
    ] {
        let mut saved = legacy.clone();
        saved.recording_source = Some(raw.to_owned());
        let json = serde_json::to_value(&saved).unwrap();
        assert_eq!(json["recordingSource"], serde_json::json!(raw));
        let restored: SavedDictation = serde_json::from_value(json).unwrap();
        let applied = restored.apply(&product, &app_initial).unwrap();
        assert_eq!(applied.settings.recording_source, Some(expected), "{raw}");
    }

    let mut unknown = legacy;
    unknown.recording_source = Some("speakers".to_owned());
    let err = unknown
        .apply(&product, &app_initial)
        .err()
        .expect("unknown recording source must fail");
    assert_eq!(err.kind, dictation_types::ErrorKind::Validation);
}

#[test]
fn multi_modifier_chords_roundtrip_and_reject_double_tap_in_saved_settings() {
    let (product, app_initial) = test_configs();

    for (mode, expected_mode) in [
        (
            "toggle-on-press",
            dictation_types::HotkeyTriggerMode::ToggleOnPress,
        ),
        (
            "hold-to-talk",
            dictation_types::HotkeyTriggerMode::HoldToTalk,
        ),
    ] {
        let mut saved =
            SavedDictation::for_new_user(&product, &app_initial, vec!["en".to_owned()]).unwrap();
        saved.hotkeys = vec![SavedHotkey {
            id: "dictate".to_owned(),
            modifiers: vec!["left-control".to_owned(), "left-meta".to_owned()],
            key: None,
            trigger_mode: mode.to_owned(),
        }];
        let json = serde_json::to_value(&saved).unwrap();
        let restored: SavedDictation = serde_json::from_value(json).unwrap();
        let applied = restored.apply(&product, &app_initial).unwrap();
        assert_eq!(
            applied.settings.hotkeys,
            vec![HotkeyBinding::modifier_combination(
                ShortcutId::new("dictate"),
                vec![
                    dictation_types::ModifierKey::LeftControl,
                    dictation_types::ModifierKey::LeftMeta,
                ],
                expected_mode,
            )]
        );
    }

    let mut invalid =
        SavedDictation::for_new_user(&product, &app_initial, vec!["en".to_owned()]).unwrap();
    invalid.hotkeys = vec![SavedHotkey {
        id: "dictate".to_owned(),
        modifiers: vec!["left-control".to_owned(), "left-meta".to_owned()],
        key: None,
        trigger_mode: "double-tap-toggle".to_owned(),
    }];
    let err = invalid
        .apply(&product, &app_initial)
        .err()
        .expect("double-tap on multi-modifier chord must fail");
    assert_eq!(err.kind, dictation_types::ErrorKind::Validation);
}

#[test]
fn paste_shortcut_reads_legacy_missing_initial_and_selected_values() {
    let (product, app_initial) = test_configs();
    let initial_shortcut = product
        .initial_settings
        .paste_shortcut
        .for_current_platform();
    assert_eq!(initial_shortcut, PasteShortcut::Standard);

    let new_user =
        SavedDictation::for_new_user(&product, &app_initial, vec!["en".to_owned()]).unwrap();
    assert_eq!(new_user.paste_shortcut.as_deref(), Some("standard"));
    let applied_new = new_user.apply(&product, &app_initial).unwrap();
    assert_eq!(applied_new.paste_shortcut, PasteShortcut::Standard);
    assert_eq!(
        applied_new.settings.paste_shortcut,
        Some(PasteShortcut::Standard)
    );

    let legacy_json = r#"{
        "languages": ["en"],
        "model": null,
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
    assert_eq!(legacy.paste_shortcut, None);
    let applied_legacy = legacy
        .apply_on(&product, &app_initial, DesktopPlatform::LinuxWayland)
        .unwrap();
    assert_eq!(applied_legacy.paste_shortcut, PasteShortcut::Standard);
    assert_eq!(
        applied_legacy.settings.paste_shortcut,
        Some(PasteShortcut::Standard)
    );

    for (raw, expected) in [
        ("standard", PasteShortcut::Standard),
        ("ctrl-shift-v", PasteShortcut::CtrlShiftV),
        ("shift-insert", PasteShortcut::ShiftInsert),
    ] {
        let mut saved = legacy.clone();
        saved.paste_shortcut = Some(raw.to_owned());
        let json = serde_json::to_value(&saved).unwrap();
        assert_eq!(json["pasteShortcut"], serde_json::json!(raw));
        let restored: SavedDictation = serde_json::from_value(json).unwrap();
        let applied = restored.apply(&product, &app_initial).unwrap();
        assert_eq!(applied.paste_shortcut, expected, "{raw}");
        assert_eq!(applied.settings.paste_shortcut, Some(expected), "{raw}");
    }

    let mut unknown = legacy;
    unknown.paste_shortcut = Some("ctrl-v".to_owned());
    let err = unknown
        .apply(&product, &app_initial)
        .err()
        .expect("unknown paste shortcut must fail");
    assert_eq!(err.kind, dictation_types::ErrorKind::Validation);
}
