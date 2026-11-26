//! Cross-platform menu bar / system tray controller.

use std::sync::{Mutex, PoisonError};

use configuration::DesktopPlatform;
use runtime::RuntimeEvent;
use tauri::image::Image;
use tauri::menu::{IsMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Emitter, Manager, Wry};

use crate::app_behavior::format_error_chain;
use crate::i18n::{lookup_path, text};
use crate::tray_menu::{
    TrayAction, TrayIconVariant, TrayMenuEntry, TrayShortcuts, TrayStatus, action_for_menu_id,
    action_for_tray_event_on, icon_variant_for, menu_entries_with, show_menu_on_left_click_for,
    tooltip_with,
};

const TRAY_ID: &str = "main";

const ICON_IDLE_TEMPLATE: Image<'static> = tauri::include_image!("icons/tray-idle-template.png");
const ICON_IDLE_COLOR: Image<'static> = tauri::include_image!("icons/tray-idle.png");
const ICON_RECORDING: Image<'static> = tauri::include_image!("icons/tray-recording.png");
const ICON_PROCESSING: Image<'static> = tauri::include_image!("icons/tray-processing.png");

#[derive(Debug, Clone)]
struct TrayState {
    status: TrayStatus,
    shortcuts_paused: bool,
    shortcuts: TrayShortcuts,
    visible: bool,
}

struct TrayController {
    state: Mutex<TrayState>,
}

fn image_for_variant(variant: TrayIconVariant) -> Image<'static> {
    match variant {
        TrayIconVariant::IdleTemplate => ICON_IDLE_TEMPLATE.clone(),
        TrayIconVariant::IdleColor => ICON_IDLE_COLOR.clone(),
        TrayIconVariant::Recording => ICON_RECORDING.clone(),
        TrayIconVariant::Processing => ICON_PROCESSING.clone(),
    }
}

fn build_menu(app: &AppHandle, state: &TrayState) -> tauri::Result<Menu<Wry>> {
    let entries = menu_entries_with(
        &app.package_info().name,
        state.status,
        state.shortcuts_paused,
        &state.shortcuts,
        text,
        lookup_path,
    );
    let mut items: Vec<Box<dyn IsMenuItem<Wry>>> = Vec::with_capacity(entries.len());
    for entry in entries {
        match entry {
            TrayMenuEntry::Item { id, label, enabled } => {
                items.push(Box::new(MenuItem::with_id(
                    app,
                    id,
                    label,
                    enabled,
                    None::<&str>,
                )?));
            }
            TrayMenuEntry::Separator => {
                items.push(Box::new(PredefinedMenuItem::separator(app)?));
            }
        }
    }
    let refs: Vec<&dyn IsMenuItem<Wry>> = items.iter().map(Box::as_ref).collect();
    Menu::with_items(app, &refs)
}

fn apply_presentation(app: &AppHandle, state: &TrayState) -> tauri::Result<()> {
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return Ok(());
    };
    let (variant, is_template) = icon_variant_for(state.status, DesktopPlatform::current());
    tray.set_icon_with_as_template(Some(image_for_variant(variant)), is_template)?;
    let tip = tooltip_with(
        &app.package_info().name,
        state.status,
        state.shortcuts_paused,
        text,
    );
    tray.set_tooltip(Some(tip))?;
    tray.set_menu(Some(build_menu(app, state)?))?;
    Ok(())
}

fn perform_action(app: &AppHandle, action: TrayAction) {
    match action {
        TrayAction::ToggleDictation => {
            let status = app
                .try_state::<TrayController>()
                .map(|ctrl| {
                    ctrl.state
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .status
                })
                .unwrap_or(TrayStatus::Idle);
            match status {
                TrayStatus::Idle => crate::dictation::trigger_dictation_from_tray(app),
                TrayStatus::Recording => crate::dictation::stop_dictation_from_tray(app),
                TrayStatus::Processing => {}
            }
        }
        TrayAction::StartTranslate => crate::dictation::trigger_translate_from_tray(app),
        TrayAction::StartAsk => crate::dictation::trigger_ask_from_tray(app),
        TrayAction::TogglePauseShortcuts => {
            let handle = app.clone();
            tauri::async_runtime::spawn_blocking(move || {
                crate::dictation::toggle_user_shortcuts_paused(&handle);
            });
        }
        TrayAction::ShowMainWindow => crate::show_main_window(app),
        TrayAction::OpenSettings => {
            crate::show_main_window(app);
            if let Err(error) = app.emit("open-settings", serde_json::json!({})) {
                log::error!(
                    target: "voicedeck::tray",
                    "could not emit open-settings from tray: {}",
                    format_error_chain(&error)
                );
            }
        }
        TrayAction::OpenHistory => {
            crate::show_main_window(app);
            if let Err(error) = app.emit("navigate-page", "history") {
                log::error!(
                    target: "voicedeck::tray",
                    "could not emit navigate-page 'history' from tray: {}",
                    format_error_chain(&error)
                );
            }
        }
        TrayAction::OpenLogsFolder => {
            let handle = app.clone();
            tauri::async_runtime::spawn_blocking(move || {
                if let Err(error) = crate::app_behavior::open_logs_folder_for(&handle) {
                    log::error!(
                        target: "voicedeck::tray",
                        "could not open logs folder from tray: {}",
                        error.message
                    );
                }
            });
        }
        TrayAction::OpenAbout => {
            crate::show_main_window(app);
            if let Err(error) = app.emit("open-settings", serde_json::json!({ "section": "about" }))
            {
                log::error!(
                    target: "voicedeck::tray",
                    "could not emit open-settings(about) from tray: {}",
                    format_error_chain(&error)
                );
            }
        }
        TrayAction::Quit => app.exit(0),
    }
}

pub fn setup(app: &AppHandle) -> tauri::Result<()> {
    let behavior = crate::app_behavior::read_saved_app_behavior(app);
    let initial_state = TrayState {
        status: TrayStatus::Idle,
        shortcuts_paused: crate::dictation::is_user_shortcuts_paused(app),
        shortcuts: crate::dictation::current_tray_shortcuts(app),
        visible: behavior.show_tray_icon,
    };
    let platform = DesktopPlatform::current();
    let (variant, is_template) = icon_variant_for(initial_state.status, platform);
    let menu = build_menu(app, &initial_state)?;
    let tooltip = tooltip_with(
        &app.package_info().name,
        initial_state.status,
        initial_state.shortcuts_paused,
        text,
    );
    let tray = TrayIconBuilder::with_id(TRAY_ID)
        .icon(image_for_variant(variant))
        .icon_as_template(is_template)
        .menu(&menu)
        .tooltip(tooltip)
        .show_menu_on_left_click(show_menu_on_left_click_for(platform))
        .on_menu_event(|app, event| {
            if let Some(action) = action_for_menu_id(event.id().as_ref()) {
                perform_action(app, action);
            }
        })
        .on_tray_icon_event(move |tray, event| {
            if let Some(action) = action_for_tray_event_on(&event, platform) {
                perform_action(tray.app_handle(), action);
            }
        })
        .build(app)?;
    if !initial_state.visible {
        tray.set_visible(false)?;
    }
    app.manage(TrayController {
        state: Mutex::new(initial_state),
    });
    Ok(())
}

/// Rebuilds the tray menu and tooltip when the app language changes.
pub fn rebuild(app: &AppHandle) -> tauri::Result<()> {
    let Some(controller) = app.try_state::<TrayController>() else {
        return Ok(());
    };
    let snapshot = controller
        .state
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    apply_presentation(app, &snapshot)
}

/// Updates the tray icon, tooltip, and menu in response to runtime state transitions.
pub fn sync_runtime_event(app: &AppHandle, event: &RuntimeEvent) {
    let Some(controller) = app.try_state::<TrayController>() else {
        return;
    };
    let snapshot = {
        let mut guard = controller
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if guard.status.apply_event(event).is_none() {
            return;
        }
        guard.clone()
    };
    if let Err(error) = apply_presentation(app, &snapshot) {
        log::error!(
            target: "voicedeck::tray",
            "could not refresh tray status presentation: {}",
            format_error_chain(&error)
        );
    }
}

/// Updates tray visibility and formatted shortcut labels after saving settings.
pub fn sync_settings(app: &AppHandle, visible: bool, shortcuts: TrayShortcuts) {
    let Some(controller) = app.try_state::<TrayController>() else {
        return;
    };
    let (visibility_changed, shortcuts_changed, snapshot) = {
        let mut guard = controller
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let vis_changed = guard.visible != visible;
        let sc_changed = guard.shortcuts != shortcuts;
        guard.visible = visible;
        guard.shortcuts = shortcuts;
        (vis_changed, sc_changed, guard.clone())
    };
    if visibility_changed
        && let Some(tray) = app.tray_by_id(TRAY_ID)
        && let Err(error) = tray.set_visible(visible)
    {
        log::error!(
            target: "voicedeck::tray",
            "could not set tray visibility to {visible}: {}",
            format_error_chain(&error)
        );
    }
    if ((visibility_changed && visible) || shortcuts_changed)
        && let Err(error) = apply_presentation(app, &snapshot)
    {
        log::error!(
            target: "voicedeck::tray",
            "could not refresh tray menu after settings update: {}",
            format_error_chain(&error)
        );
    }
}

/// Updates the tray menu and tooltip when the user pauses or resumes global shortcuts.
pub fn sync_shortcuts_paused(app: &AppHandle, paused: bool) {
    let Some(controller) = app.try_state::<TrayController>() else {
        return;
    };
    let snapshot = {
        let mut guard = controller
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if guard.shortcuts_paused == paused {
            return;
        }
        guard.shortcuts_paused = paused;
        guard.clone()
    };
    if let Err(error) = apply_presentation(app, &snapshot) {
        log::error!(
            target: "voicedeck::tray",
            "could not refresh tray menu after shortcut pause change: {}",
            format_error_chain(&error)
        );
    }
}
