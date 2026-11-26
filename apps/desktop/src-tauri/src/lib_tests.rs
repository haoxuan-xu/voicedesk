#[test]
fn the_product_sections_load() {
    let app = super::app_config();
    assert!(!app.initial_settings.correction_enabled);
    assert!(app.initial_settings.llm_model.is_none());
    assert!(!app.initial_settings.correction_prompt.trim().is_empty());
    assert!(
        app.initial_settings
            .correction_dictionary_template
            .contains("{terms}")
    );
    assert!(app.initial_settings.learning_enabled);
    assert!(
        app.initial_settings
            .translation_prompt
            .contains("{target_language}")
    );
    assert!(
        app.initial_settings
            .translation_dictionary_template
            .contains("{terms}")
    );
    assert!(!app.initial_settings.ask_prompt.trim().is_empty());
    assert!(
        app.initial_settings
            .ask_dictionary_template
            .contains("{terms}")
    );
    assert!(app.capsule.top_offset > 0.0);
    assert!(app.capsule.bottom_offset > 0.0);
    assert!(app.initial_settings.show_overlay);
    assert!(
        app.initial_settings
            .overlay_position
            .parse::<crate::capsule::OverlayPosition>()
            .is_ok()
    );
    assert!(app.ask_card.width > 0.0);
    assert!(app.ask_card.min_height > 0.0);
    assert!(app.ask_card.max_height >= app.ask_card.min_height);
    assert!(app.dictionary.max_import_bytes > 0);
    assert!(app.dictionary.max_preview_errors > 0);
    app.logging.validate();
    assert!(!app.llm_presets.is_empty());
    for preset in &app.llm_presets {
        assert!(!preset.id.trim().is_empty());
        assert!(!preset.name.trim().is_empty());
        llm_cloud::normalize_chat_completions_endpoint(&preset.endpoint).unwrap();
    }
}

#[test]
fn window_focus_tracks_interactive_windows_and_ignores_capsule() {
    super::note_window_focus(super::MAIN_WINDOW, false);
    assert!(!super::is_main_window_focused());
    assert!(!super::is_editable_focused());

    super::note_window_focus(super::capsule::LABEL, true);
    assert!(!super::is_main_window_focused());
    super::note_window_focus(super::ask_card::LABEL, true);
    assert!(!super::is_main_window_focused());

    super::note_window_focus(super::MAIN_WINDOW, true);
    super::set_editable_focused(true);
    assert!(super::is_main_window_focused());
    assert!(super::is_editable_focused());

    super::note_window_focus(super::capsule::LABEL, false);
    super::note_window_focus(super::ask_card::LABEL, false);
    assert!(super::is_main_window_focused());
    assert!(super::is_editable_focused());

    super::note_window_focus(super::MAIN_WINDOW, false);
    assert!(!super::is_main_window_focused());
    assert!(!super::is_editable_focused());
}

#[test]
fn window_state_denylist_excludes_floating_overlays() {
    assert!(super::WINDOW_STATE_DENYLIST.contains(&super::capsule::LABEL));
    assert!(super::WINDOW_STATE_DENYLIST.contains(&super::ask_card::LABEL));
}
