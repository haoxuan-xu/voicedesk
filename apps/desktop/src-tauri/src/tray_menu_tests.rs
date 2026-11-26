use configuration::DesktopPlatform;
use dictation_types::{InputLevel, TranscriptId};
use pipeline::{DictationState, PipelineEvent};
use runtime::RuntimeEvent;
use tauri::tray::{MouseButton, MouseButtonState, TrayIconEvent, TrayIconId};
use tauri::{PhysicalPosition, Rect};

use super::*;
use crate::i18n::{lookup_path_for, text_for};

fn sample_shortcuts(platform: DesktopPlatform) -> TrayShortcuts {
    TrayShortcuts {
        platform,
        dictate: Some(ShortcutDisplay {
            modifiers: vec!["fn".to_owned()],
            key: None,
        }),
        translate: Some(ShortcutDisplay {
            modifiers: vec!["fn".to_owned(), "left-shift".to_owned()],
            key: None,
        }),
        ask: Some(ShortcutDisplay {
            modifiers: vec!["fn".to_owned()],
            key: Some("space".to_owned()),
        }),
    }
}

#[test]
fn tray_menu_lists_all_required_entries_localized_in_every_language() {
    let shortcuts = sample_shortcuts(DesktopPlatform::Macos);
    for language in ["en", "zh-CN", "zh-TW"] {
        let entries = menu_entries_with(
            "VoiceDeck",
            TrayStatus::Idle,
            false,
            &shortcuts,
            |key, values| text_for(language, key, values),
            |path| lookup_path_for(language, path),
        );
        let items: Vec<(&'static str, &str, bool)> = entries
            .iter()
            .filter_map(|entry| match entry {
                TrayMenuEntry::Item { id, label, enabled } => Some((*id, label.as_str(), *enabled)),
                TrayMenuEntry::Separator => None,
            })
            .collect();
        let ids: Vec<&str> = items.iter().map(|(id, _, _)| *id).collect();
        assert_eq!(
            ids,
            vec![
                TOGGLE_DICTATION,
                TRANSLATE,
                ASK,
                TOGGLE_PAUSE_SHORTCUTS,
                SHOW,
                SETTINGS,
                HISTORY,
                OPEN_LOGS_FOLDER,
                ABOUT,
                QUIT,
            ],
            "unexpected tray item ids for {language}"
        );
        assert!(
            items
                .iter()
                .all(|(_, label, enabled)| !label.is_empty() && *enabled)
        );
        assert!(items[0].1.contains("Fn"), "{language}: {}", items[0].1);
        assert!(items[1].1.contains("Fn"), "{language}: {}", items[1].1);
        assert!(items[2].1.contains("Fn"), "{language}: {}", items[2].1);
        assert!(
            items[8].1.contains("VoiceDeck"),
            "{language}: {}",
            items[8].1
        );
        assert!(
            items[9].1.contains("VoiceDeck"),
            "{language}: {}",
            items[9].1
        );
    }
}

#[test]
fn tray_menu_reflects_recording_processing_and_paused_states() {
    let shortcuts = sample_shortcuts(DesktopPlatform::Macos);

    let recording_entries = menu_entries_with(
        "VoiceDeck",
        TrayStatus::Recording,
        false,
        &shortcuts,
        |key, values| text_for("en", key, values),
        |path| lookup_path_for("en", path),
    );
    let rec_items: Vec<_> = recording_entries
        .iter()
        .filter_map(|entry| match entry {
            TrayMenuEntry::Item { id, label, enabled } => Some((*id, label.as_str(), *enabled)),
            TrayMenuEntry::Separator => None,
        })
        .collect();
    assert_eq!(
        rec_items[0],
        (TOGGLE_DICTATION, "Stop Dictation (Fn)", true)
    );
    assert!(
        !rec_items[1].2,
        "Translate must be disabled while recording"
    );
    assert!(!rec_items[2].2, "Ask must be disabled while recording");

    let processing_entries = menu_entries_with(
        "VoiceDeck",
        TrayStatus::Processing,
        true,
        &shortcuts,
        |key, values| text_for("en", key, values),
        |path| lookup_path_for("en", path),
    );
    let proc_items: Vec<_> = processing_entries
        .iter()
        .filter_map(|entry| match entry {
            TrayMenuEntry::Item { id, label, enabled } => Some((*id, label.as_str(), *enabled)),
            TrayMenuEntry::Separator => None,
        })
        .collect();
    assert_eq!(proc_items[0], (TOGGLE_DICTATION, "Processing…", false));
    assert!(!proc_items[1].2);
    assert!(!proc_items[2].2);
    assert_eq!(
        proc_items[3],
        (TOGGLE_PAUSE_SHORTCUTS, "Resume Shortcuts", true)
    );
}

#[test]
fn format_shortcut_adapts_modifiers_and_named_keys_for_every_platform() {
    let mac = ShortcutDisplay {
        modifiers: vec!["fn".to_owned(), "left-shift".to_owned()],
        key: Some("space".to_owned()),
    };
    assert_eq!(
        format_shortcut(&mac, DesktopPlatform::Macos, |path| {
            lookup_path_for("en", path)
        }),
        Some("Fn + Left ⇧ + Space".to_owned())
    );
    assert_eq!(
        format_shortcut(&mac, DesktopPlatform::Macos, |path| {
            lookup_path_for("zh-TW", path)
        }),
        Some("Fn + 左 ⇧ + 空白鍵".to_owned())
    );

    let win = ShortcutDisplay {
        modifiers: vec!["right-alt".to_owned()],
        key: None,
    };
    assert_eq!(
        format_shortcut(&win, DesktopPlatform::Windows, |path| {
            lookup_path_for("en", path)
        }),
        Some("Right Alt".to_owned())
    );

    let linux_x11 = ShortcutDisplay {
        modifiers: vec!["left-meta".to_owned()],
        key: Some("k".to_owned()),
    };
    assert_eq!(
        format_shortcut(&linux_x11, DesktopPlatform::Linux, |path| {
            lookup_path_for("en", path)
        }),
        Some("Left Super + K".to_owned())
    );

    let wayland = ShortcutDisplay {
        modifiers: vec!["left-control".to_owned(), "left-alt".to_owned()],
        key: Some("space".to_owned()),
    };
    assert_eq!(
        format_shortcut(&wayland, DesktopPlatform::LinuxWayland, |path| {
            lookup_path_for("en", path)
        }),
        Some("Ctrl + Alt + Space".to_owned())
    );

    let empty = ShortcutDisplay {
        modifiers: Vec::new(),
        key: None,
    };
    assert_eq!(
        format_shortcut(&empty, DesktopPlatform::Macos, |path| {
            lookup_path_for("en", path)
        }),
        None
    );
}

#[test]
fn tray_status_tracks_runtime_events_through_listening_processing_and_completion() {
    let mut status = TrayStatus::Idle;
    assert_eq!(
        status.apply_event(&RuntimeEvent::Listening(InputLevel::new())),
        Some(TrayStatus::Recording)
    );
    assert_eq!(status, TrayStatus::Recording);

    assert_eq!(
        status.apply_event(&RuntimeEvent::Dictation(PipelineEvent::StateChanged {
            id: TranscriptId::new("t1"),
            from: DictationState::Recording,
            to: DictationState::Processing,
        })),
        Some(TrayStatus::Processing)
    );
    assert_eq!(status, TrayStatus::Processing);

    assert_eq!(
        status.apply_event(&RuntimeEvent::Dictation(PipelineEvent::StateChanged {
            id: TranscriptId::new("t1"),
            from: DictationState::Processing,
            to: DictationState::Idle,
        })),
        Some(TrayStatus::Idle)
    );
    assert_eq!(status, TrayStatus::Idle);

    assert_eq!(status.apply_event(&RuntimeEvent::ModelMissing), None);
}

#[test]
fn tray_icon_metadata_uses_template_only_for_macos_idle_and_distinct_assets_per_state() {
    assert_eq!(
        icon_variant_for(TrayStatus::Idle, DesktopPlatform::Macos),
        (TrayIconVariant::IdleTemplate, true)
    );
    assert_eq!(
        icon_variant_for(TrayStatus::Idle, DesktopPlatform::Windows),
        (TrayIconVariant::IdleColor, false)
    );
    assert_eq!(
        icon_variant_for(TrayStatus::Idle, DesktopPlatform::Linux),
        (TrayIconVariant::IdleColor, false)
    );
    assert_eq!(
        icon_variant_for(TrayStatus::Recording, DesktopPlatform::Macos),
        (TrayIconVariant::Recording, false)
    );
    assert_eq!(
        icon_variant_for(TrayStatus::Processing, DesktopPlatform::Macos),
        (TrayIconVariant::Processing, false)
    );
}

#[test]
fn tray_event_and_menu_dispatch_handle_all_actions_and_platform_click_behavior() {
    for (id, expected) in [
        (TOGGLE_DICTATION, TrayAction::ToggleDictation),
        (TRANSLATE, TrayAction::StartTranslate),
        (ASK, TrayAction::StartAsk),
        (TOGGLE_PAUSE_SHORTCUTS, TrayAction::TogglePauseShortcuts),
        (SHOW, TrayAction::ShowMainWindow),
        (SETTINGS, TrayAction::OpenSettings),
        (HISTORY, TrayAction::OpenHistory),
        (OPEN_LOGS_FOLDER, TrayAction::OpenLogsFolder),
        (ABOUT, TrayAction::OpenAbout),
        (QUIT, TrayAction::Quit),
    ] {
        assert_eq!(action_for_menu_id(id), Some(expected), "{id}");
    }
    assert_eq!(action_for_menu_id("quit"), None);
    assert_eq!(action_for_menu_id("settings"), None);
    assert_eq!(action_for_menu_id("unknown"), None);

    let click = TrayIconEvent::Click {
        id: TrayIconId::new("main"),
        position: PhysicalPosition::new(0.0, 0.0),
        rect: Rect::default(),
        button: MouseButton::Left,
        button_state: MouseButtonState::Up,
    };
    assert_eq!(
        action_for_tray_event_on(&click, DesktopPlatform::Macos),
        None
    );
    assert_eq!(
        action_for_tray_event_on(&click, DesktopPlatform::Windows),
        Some(TrayAction::ShowMainWindow)
    );
    assert_eq!(
        action_for_tray_event_on(&click, DesktopPlatform::Linux),
        Some(TrayAction::ShowMainWindow)
    );
    assert!(show_menu_on_left_click_for(DesktopPlatform::Macos));
    assert!(!show_menu_on_left_click_for(DesktopPlatform::Windows));
    assert!(!show_menu_on_left_click_for(DesktopPlatform::Linux));
}

#[test]
fn tooltip_describes_status_and_paused_state_in_every_language() {
    for language in ["en", "zh-CN", "zh-TW"] {
        let idle = tooltip_with("VoiceDeck", TrayStatus::Idle, false, |k, v| {
            text_for(language, k, v)
        });
        assert_eq!(idle, "VoiceDeck");
        let paused = tooltip_with("VoiceDeck", TrayStatus::Idle, true, |k, v| {
            text_for(language, k, v)
        });
        let listening = tooltip_with("VoiceDeck", TrayStatus::Recording, false, |k, v| {
            text_for(language, k, v)
        });
        let processing = tooltip_with("VoiceDeck", TrayStatus::Processing, false, |k, v| {
            text_for(language, k, v)
        });
        assert_ne!(paused, idle);
        assert_ne!(listening, idle);
        assert_ne!(processing, listening);
    }
}
