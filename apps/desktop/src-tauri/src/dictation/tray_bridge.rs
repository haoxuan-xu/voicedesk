//! Bridge between system tray actions and the dictation runtime/settings.

use configuration::DesktopPlatform;
use dictation_types::{ModeId, ShortcutId};
use tauri::{AppHandle, Manager};

use super::saved::{
    ASK_MODE_ID, ASK_SHORTCUT_ID, DICTATE_SHORTCUT_ID, SavedHotkey, TRANSLATE_MODE_ID,
    TRANSLATE_SHORTCUT_ID,
};
use super::{Dictation, key_capture, load, load_for_dictation};

pub(super) fn tray_shortcuts_from_saved(
    hotkeys: &[SavedHotkey],
    platform: DesktopPlatform,
) -> crate::tray_menu::TrayShortcuts {
    let find = |id: &str| {
        hotkeys.iter().find(|hotkey| hotkey.id == id).map(|hotkey| {
            crate::tray_menu::ShortcutDisplay {
                modifiers: hotkey.modifiers.clone(),
                key: hotkey.key.clone(),
            }
        })
    };
    crate::tray_menu::TrayShortcuts {
        platform,
        dictate: find(DICTATE_SHORTCUT_ID),
        translate: find(TRANSLATE_SHORTCUT_ID),
        ask: find(ASK_SHORTCUT_ID),
    }
}

pub(crate) fn current_tray_shortcuts(app: &AppHandle) -> crate::tray_menu::TrayShortcuts {
    if let Some(dictation) = app.try_state::<Dictation>() {
        let platform = dictation.initial_hotkey_platform;
        if let Some(saved) = load_for_dictation(app, &dictation) {
            return tray_shortcuts_from_saved(&saved.hotkeys, platform);
        }
        let initials: Vec<SavedHotkey> = dictation
            .product
            .initial_settings
            .hotkeys
            .for_platform(platform)
            .iter()
            .map(SavedHotkey::from)
            .collect();
        return tray_shortcuts_from_saved(&initials, platform);
    }
    if let Some(saved) = load(app) {
        return tray_shortcuts_from_saved(&saved.hotkeys, DesktopPlatform::current());
    }
    crate::tray_menu::TrayShortcuts::default()
}

pub(crate) fn is_user_shortcuts_paused(app: &AppHandle) -> bool {
    app.try_state::<Dictation>()
        .is_some_and(|dictation| dictation.recording_globe.is_user_paused())
}

pub(crate) fn toggle_user_shortcuts_paused(app: &AppHandle) {
    let Some(dictation) = app.try_state::<Dictation>() else {
        log::warn!(
            target: "voicedeck::tray",
            "cannot toggle shortcut pause because dictation is not initialized"
        );
        return;
    };
    let next_paused = !dictation.recording_globe.is_user_paused();
    match key_capture::set_user_shortcuts_paused(
        &dictation.runtime,
        &dictation.recording_globe,
        dictation.globe.as_deref(),
        next_paused,
    ) {
        Ok(()) => crate::tray::sync_shortcuts_paused(app, next_paused),
        Err(error) => {
            log::error!(
                target: "voicedeck::tray",
                "failed to set shortcut pause state to {next_paused}: {}",
                error.message
            );
        }
    }
}

pub(crate) fn trigger_dictation_from_tray(app: &AppHandle) {
    if let Some(dictation) = app.try_state::<Dictation>() {
        dictation
            .runtime
            .trigger_start(ShortcutId::new(DICTATE_SHORTCUT_ID), None);
    } else {
        log::warn!(
            target: "voicedeck::tray",
            "cannot start dictation from tray because dictation is not initialized"
        );
        crate::show_main_window(app);
    }
}

pub(crate) fn stop_dictation_from_tray(app: &AppHandle) {
    if let Some(dictation) = app.try_state::<Dictation>() {
        dictation.runtime.trigger_stop();
    }
}

pub(crate) fn trigger_translate_from_tray(app: &AppHandle) {
    if let Some(dictation) = app.try_state::<Dictation>() {
        dictation.runtime.trigger_start(
            ShortcutId::new(TRANSLATE_SHORTCUT_ID),
            Some(ModeId::new(TRANSLATE_MODE_ID)),
        );
    } else {
        log::warn!(
            target: "voicedeck::tray",
            "cannot start translation from tray because dictation is not initialized"
        );
        crate::show_main_window(app);
    }
}

pub(crate) fn trigger_ask_from_tray(app: &AppHandle) {
    if let Some(dictation) = app.try_state::<Dictation>() {
        dictation.runtime.trigger_start(
            ShortcutId::new(ASK_SHORTCUT_ID),
            Some(ModeId::new(ASK_MODE_ID)),
        );
    } else {
        log::warn!(
            target: "voicedeck::tray",
            "cannot start ask mode from tray because dictation is not initialized"
        );
        crate::show_main_window(app);
    }
}

#[cfg(test)]
#[path = "tray_bridge_tests.rs"]
mod tests;
