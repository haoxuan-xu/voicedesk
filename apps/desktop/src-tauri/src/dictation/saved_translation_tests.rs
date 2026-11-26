use configuration::{DesktopPlatform, ProductConfig};
use dictation_types::{ErrorKind, Language, LlmCapability, ModeId, ModeOutput, ModelId};

use super::*;

const PRODUCT_FILE: &str = include_str!("../../../../../product.conf.json");

fn test_configs() -> (ProductConfig, crate::InitialSettings) {
    let product = ProductConfig::from_json(PRODUCT_FILE).unwrap();
    let app_initial = crate::app_config().initial_settings;
    (product, app_initial)
}

#[test]
fn new_user_translation_starts_with_no_default_language_or_model_and_attaches_translate_mode() {
    let (product, app_initial) = test_configs();
    for platform in DesktopPlatform::ALL {
        let saved = SavedDictation::for_new_user_on(
            &product,
            &app_initial,
            *platform,
            vec!["en".to_owned()],
        )
        .unwrap();
        assert_eq!(saved.translation_target_language, None);
        assert_eq!(saved.translation_llm_model, None);
        assert_eq!(saved.ask_llm_model, None);

        let applied = saved.apply_on(&product, &app_initial, *platform).unwrap();
        let translate_binding = applied
            .settings
            .hotkeys
            .iter()
            .find(|binding| binding.id.as_str() == TRANSLATE_SHORTCUT_ID)
            .expect("translate shortcut present");
        assert_eq!(
            translate_binding.mode_id,
            Some(ModeId::new(TRANSLATE_MODE_ID))
        );
        let ask_binding = applied
            .settings
            .hotkeys
            .iter()
            .find(|binding| binding.id.as_str() == ASK_SHORTCUT_ID)
            .expect("ask shortcut present");
        assert_eq!(ask_binding.mode_id, Some(ModeId::new(ASK_MODE_ID)));
        let dictate_binding = applied
            .settings
            .hotkeys
            .iter()
            .find(|binding| binding.id.as_str() == "dictate")
            .expect("dictate shortcut present");
        assert_eq!(dictate_binding.mode_id, None);

        assert_eq!(applied.modes.len(), 2);
        assert_eq!(applied.modes[0].mode.id, ModeId::new(TRANSLATE_MODE_ID));
        assert_eq!(applied.modes[0].mode.target_language, None);
        assert_eq!(applied.modes[0].llm_model_id, None);
        assert_eq!(
            applied.modes[0]
                .mode
                .llm
                .as_ref()
                .map(|step| step.prompt_template.as_str()),
            Some(app_initial.translation_prompt.as_str())
        );
        assert_eq!(
            applied.modes[0].dictionary_template.as_deref(),
            Some(app_initial.translation_dictionary_template.as_str())
        );
        assert_eq!(applied.modes[1].mode.id, ModeId::new(ASK_MODE_ID));
        assert_eq!(applied.modes[1].mode.output, ModeOutput::DisplayOnly);
        assert_eq!(applied.modes[1].llm_model_id, None);
        assert_eq!(
            applied.modes[1].required_capability,
            Some(LlmCapability::Ask)
        );
        assert_eq!(
            applied.modes[1]
                .mode
                .llm
                .as_ref()
                .map(|step| step.prompt_template.as_str()),
            Some(app_initial.ask_prompt.as_str())
        );
        assert_eq!(
            applied.modes[1].dictionary_template.as_deref(),
            Some(app_initial.ask_dictionary_template.as_str())
        );
    }
}

#[test]
fn translation_target_language_and_model_roundtrip_accept_any_bcp47_and_reject_invalid_tags() {
    let (product, app_initial) = test_configs();
    let mut saved =
        SavedDictation::for_new_user(&product, &app_initial, vec!["en".to_owned()]).unwrap();
    saved.translation_target_language = Some("pt-BR".to_owned());
    saved.translation_llm_model = Some("deepseek-flash".to_owned());

    let json = serde_json::to_value(&saved).unwrap();
    assert_eq!(
        json["translationTargetLanguage"],
        serde_json::json!("pt-BR")
    );
    assert_eq!(
        json["translationLlmModel"],
        serde_json::json!("deepseek-flash")
    );

    let restored: SavedDictation = serde_json::from_value(json).unwrap();
    let applied = restored.apply(&product, &app_initial).unwrap();
    assert_eq!(
        applied.modes[0].mode.target_language,
        Some(Language::parse("pt-BR").unwrap())
    );
    assert_eq!(
        applied.modes[0].llm_model_id,
        Some(ModelId::new("deepseek-flash"))
    );

    let mut blank = restored.clone();
    blank.translation_target_language = Some("   ".to_owned());
    blank.translation_llm_model = Some("   ".to_owned());
    let applied_blank = blank.apply(&product, &app_initial).unwrap();
    assert_eq!(applied_blank.modes[0].mode.target_language, None);
    assert_eq!(applied_blank.modes[0].llm_model_id, None);

    for tag in ["ja", "zh-Hant", "de-AT", "sw", "yue"] {
        let mut candidate = restored.clone();
        candidate.translation_target_language = Some(tag.to_owned());
        let applied = candidate.apply(&product, &app_initial).unwrap();
        assert_eq!(
            applied.modes[0].mode.target_language,
            Some(Language::parse(tag).unwrap())
        );
    }

    let mut invalid = restored;
    invalid.translation_target_language = Some("not a valid tag!!!".to_owned());
    let err = invalid
        .apply(&product, &app_initial)
        .err()
        .expect("invalid language tag must fail");
    assert_eq!(err.kind, ErrorKind::Validation);
}

#[test]
fn fill_missing_defaults_adds_translate_shortcut_to_legacy_settings_unless_colliding() {
    let (product, _app_initial) = test_configs();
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
        "hotkeys": [
            {"id": "dictate", "modifiers": ["fn"], "key": null, "triggerMode": "toggle-on-press"}
        ],
        "removeFillers": true,
        "customFillers": []
    }"#;

    let mut migrated: SavedDictation = serde_json::from_str(legacy_json).unwrap();
    assert_eq!(migrated.translation_target_language, None);
    assert_eq!(migrated.translation_llm_model, None);
    assert_eq!(migrated.ask_llm_model, None);
    migrated.fill_missing_defaults(&product, DesktopPlatform::Macos);
    assert_eq!(migrated.hotkeys.len(), 3);
    assert_eq!(migrated.hotkeys[1].id, TRANSLATE_SHORTCUT_ID);
    assert_eq!(migrated.hotkeys[1].modifiers, vec!["fn", "left-shift"]);
    assert_eq!(migrated.hotkeys[1].key, None);
    assert_eq!(migrated.hotkeys[1].trigger_mode, "toggle-on-press");
    assert_eq!(migrated.hotkeys[2].id, ASK_SHORTCUT_ID);
    assert_eq!(migrated.hotkeys[2].modifiers, vec!["fn"]);
    assert_eq!(migrated.hotkeys[2].key.as_deref(), Some("space"));
    assert_eq!(migrated.hotkeys[2].trigger_mode, "toggle-on-press");

    migrated.fill_missing_defaults(&product, DesktopPlatform::Macos);
    assert_eq!(migrated.hotkeys.len(), 3);

    let mut macos_colliding: SavedDictation = serde_json::from_str(legacy_json).unwrap();
    macos_colliding.hotkeys = vec![SavedHotkey {
        id: "dictate".to_owned(),
        modifiers: vec!["fn".to_owned(), "left-shift".to_owned()],
        key: None,
        trigger_mode: "toggle-on-press".to_owned(),
    }];
    macos_colliding.fill_missing_defaults(&product, DesktopPlatform::Macos);
    assert_eq!(
        macos_colliding
            .hotkeys
            .iter()
            .map(|h| h.id.as_str())
            .collect::<Vec<_>>(),
        vec!["dictate", ASK_SHORTCUT_ID]
    );

    let mut colliding: SavedDictation = serde_json::from_str(legacy_json).unwrap();
    colliding.hotkeys = vec![SavedHotkey {
        id: "dictate".to_owned(),
        modifiers: vec!["right-alt".to_owned(), "right-shift".to_owned()],
        key: None,
        trigger_mode: "toggle-on-press".to_owned(),
    }];
    colliding.fill_missing_defaults(&product, DesktopPlatform::Windows);
    assert_eq!(
        colliding
            .hotkeys
            .iter()
            .map(|h| h.id.as_str())
            .collect::<Vec<_>>(),
        vec!["dictate", ASK_SHORTCUT_ID]
    );

    let mut wayland_colliding: SavedDictation = serde_json::from_str(legacy_json).unwrap();
    wayland_colliding.hotkeys = vec![SavedHotkey {
        id: "dictate".to_owned(),
        modifiers: vec![
            "right-control".to_owned(),
            "right-alt".to_owned(),
            "right-shift".to_owned(),
        ],
        key: Some("space".to_owned()),
        trigger_mode: "toggle-on-press".to_owned(),
    }];
    wayland_colliding.fill_missing_defaults(&product, DesktopPlatform::LinuxWayland);
    assert_eq!(
        wayland_colliding
            .hotkeys
            .iter()
            .map(|h| h.id.as_str())
            .collect::<Vec<_>>(),
        vec!["dictate", ASK_SHORTCUT_ID]
    );
}

#[test]
fn apply_rejects_duplicate_shortcut_ids_and_colliding_keys() {
    let (product, app_initial) = test_configs();
    let mut dup_id =
        SavedDictation::for_new_user(&product, &app_initial, vec!["en".to_owned()]).unwrap();
    dup_id.hotkeys = vec![
        SavedHotkey {
            id: "dictate".to_owned(),
            modifiers: vec!["left-control".to_owned()],
            key: None,
            trigger_mode: "toggle-on-press".to_owned(),
        },
        SavedHotkey {
            id: "dictate".to_owned(),
            modifiers: vec!["right-control".to_owned()],
            key: None,
            trigger_mode: "toggle-on-press".to_owned(),
        },
    ];
    assert_eq!(
        dup_id.apply(&product, &app_initial).err().unwrap().kind,
        ErrorKind::Validation
    );

    let mut dup_keys =
        SavedDictation::for_new_user(&product, &app_initial, vec!["en".to_owned()]).unwrap();
    dup_keys.hotkeys = vec![
        SavedHotkey {
            id: "dictate".to_owned(),
            modifiers: vec!["left-control".to_owned(), "left-alt".to_owned()],
            key: Some("space".to_owned()),
            trigger_mode: "toggle-on-press".to_owned(),
        },
        SavedHotkey {
            id: "translate".to_owned(),
            modifiers: vec!["left-alt".to_owned(), "left-control".to_owned()],
            key: Some("space".to_owned()),
            trigger_mode: "hold-to-talk".to_owned(),
        },
    ];
    assert_eq!(
        dup_keys
            .apply_on(&product, &app_initial, DesktopPlatform::Windows)
            .err()
            .unwrap()
            .kind,
        ErrorKind::Validation
    );

    let mut opposite_sides =
        SavedDictation::for_new_user(&product, &app_initial, vec!["en".to_owned()]).unwrap();
    opposite_sides.hotkeys = vec![
        SavedHotkey {
            id: "dictate".to_owned(),
            modifiers: vec!["left-control".to_owned(), "left-alt".to_owned()],
            key: Some("space".to_owned()),
            trigger_mode: "toggle-on-press".to_owned(),
        },
        SavedHotkey {
            id: "translate".to_owned(),
            modifiers: vec!["right-control".to_owned(), "right-alt".to_owned()],
            key: Some("space".to_owned()),
            trigger_mode: "toggle-on-press".to_owned(),
        },
    ];
    assert!(
        opposite_sides
            .apply_on(&product, &app_initial, DesktopPlatform::Linux)
            .is_ok()
    );
    assert_eq!(
        opposite_sides
            .apply_on(&product, &app_initial, DesktopPlatform::LinuxWayland)
            .err()
            .unwrap()
            .kind,
        ErrorKind::Validation
    );
}

#[test]
fn ask_shortcut_is_registered_participates_in_conflicts_and_persists_model() {
    let (product, app_initial) = test_configs();
    for platform in DesktopPlatform::ALL {
        let saved = SavedDictation::for_new_user_on(
            &product,
            &app_initial,
            *platform,
            vec!["en".to_owned()],
        )
        .unwrap();
        assert!(
            saved
                .hotkeys
                .iter()
                .any(|hotkey| hotkey.id == ASK_SHORTCUT_ID),
            "{platform:?} new user settings must include ask shortcut"
        );
        let applied = saved.apply_on(&product, &app_initial, *platform).unwrap();
        let ask = applied
            .settings
            .hotkeys
            .iter()
            .find(|binding| binding.id.as_str() == ASK_SHORTCUT_ID)
            .expect("ask binding must be registered");
        assert_eq!(ask.mode_id, Some(ModeId::new(ASK_MODE_ID)));
    }

    let mut colliding = SavedDictation::for_new_user_on(
        &product,
        &app_initial,
        DesktopPlatform::Macos,
        vec!["en".to_owned()],
    )
    .unwrap();
    colliding.hotkeys[0] = SavedHotkey {
        id: "dictate".to_owned(),
        modifiers: vec!["fn".to_owned()],
        key: Some("space".to_owned()),
        trigger_mode: "toggle-on-press".to_owned(),
    };
    assert_eq!(
        colliding
            .apply_on(&product, &app_initial, DesktopPlatform::Macos)
            .err()
            .unwrap()
            .kind,
        ErrorKind::Validation
    );

    let mut with_model =
        SavedDictation::for_new_user(&product, &app_initial, vec!["en".to_owned()]).unwrap();
    with_model.ask_llm_model = Some("  system-llm  ".to_owned());
    let json = serde_json::to_value(&with_model).unwrap();
    assert_eq!(json["askLlmModel"], serde_json::json!("  system-llm  "));
    let restored: SavedDictation = serde_json::from_value(json).unwrap();
    let applied = restored.apply(&product, &app_initial).unwrap();
    let ask_mode = applied
        .modes
        .iter()
        .find(|mode| mode.mode.id == ModeId::new(ASK_MODE_ID))
        .expect("ask mode setup");
    assert_eq!(ask_mode.llm_model_id, Some(ModelId::new("system-llm")));
}
