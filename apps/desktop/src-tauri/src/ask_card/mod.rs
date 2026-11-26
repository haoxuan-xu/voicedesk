//! The floating answer card for Ask anything: floats above the user's active screen without
//! activating the application or stealing focus, streams the reply, allows mouse scrolling, text
//! selection, and copying, and dismisses via global Escape, its close button, or the next
//! dictation/mode shortcut.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
mod state;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
use linux as platform;
#[cfg(target_os = "macos")]
use macos as platform;
#[cfg(windows)]
use windows as platform;
#[cfg(not(any(target_os = "macos", windows, target_os = "linux")))]
mod platform {
    use tauri::{LogicalSize, WebviewWindow};

    use super::{CardPlacement, position_in_work_area};

    pub(super) fn configure(
        _window: &WebviewWindow,
        _width: f64,
        _height: f64,
    ) -> tauri::Result<()> {
        Ok(())
    }

    pub(super) fn apply_geometry(
        window: &WebviewWindow,
        width: f64,
        height: f64,
        placement: CardPlacement,
    ) {
        let _ = window.set_size(LogicalSize::new(width, height));
        if let CardPlacement::Anchored {
            anchor: Some(anchor),
            bottom_offset,
        } = placement
        {
            let pos = position_in_work_area(anchor, width, height, bottom_offset);
            let _ = window.set_position(pos);
        }
    }

    pub(super) fn show(window: &WebviewWindow) {
        let _ = window.show();
    }

    pub(super) fn hide(window: &WebviewWindow) {
        let _ = window.hide();
    }

    pub(super) fn invalidate_shadow() {}

    pub(super) fn start_drag(window: &WebviewWindow) -> bool {
        window.start_dragging().is_ok()
    }
}

use std::sync::{Mutex, PoisonError};

use serde::Serialize;
#[cfg(any(not(windows), test))]
use tauri::LogicalPosition;
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

use crate::active_monitor::{MonitorWorkArea, target_work_area};
use crate::dictation::problem::Problem;

pub(crate) use state::AskCardView;
use state::{CardPlacement, CardState, ResizeAction, clamp_height};

pub(crate) const LABEL: &str = "ask-card";
const EVENT: &str = "ask-card";
const OPEN_SETTINGS_EVENT: &str = "open-settings";
const ALLOWED_SETTINGS_SECTIONS: &[&str] = &["ask", "models"];

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct OpenSettingsPayload {
    section: String,
}

static STATE: Mutex<Option<CardState>> = Mutex::new(None);

fn with_state<R>(f: impl FnOnce(&mut CardState) -> R) -> R {
    let mut guard = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    let state = guard.get_or_insert_with(CardState::new);
    f(state)
}

fn config() -> crate::AskCardConfig {
    crate::app_config().ask_card
}

/// Returns an adjusted top Y coordinate when a downward resize would extend past the bottom of
/// `work_top..work_top + work_height`, keeping the top edge inside the work area on short screens.
#[cfg(any(windows, target_os = "linux", test))]
pub(super) fn clamped_top_left_y(
    current_top: f64,
    height: f64,
    work_top: f64,
    work_height: f64,
) -> Option<f64> {
    let work_bottom = work_top + work_height;
    if current_top + height <= work_bottom {
        return None;
    }
    let clamped = (work_bottom - height).max(work_top);
    (clamped < current_top).then_some(clamped)
}

#[cfg(any(not(windows), test))]
fn position_in_work_area(
    anchor: MonitorWorkArea,
    width: f64,
    height: f64,
    bottom_offset: f64,
) -> LogicalPosition<f64> {
    let left = f64::from(anchor.area.position.x) / anchor.scale;
    let top = f64::from(anchor.area.position.y) / anchor.scale;
    let area_width = f64::from(anchor.area.size.width) / anchor.scale;
    let area_height = f64::from(anchor.area.size.height) / anchor.scale;
    LogicalPosition::new(
        left + (area_width - width) / 2.0,
        top + area_height - height - bottom_offset,
    )
}

#[cfg(any(windows, test))]
fn physical_position_in_work_area(
    anchor: MonitorWorkArea,
    width: f64,
    height: f64,
    bottom_offset: f64,
) -> tauri::PhysicalPosition<i32> {
    let card_w = width * anchor.scale;
    let card_h = height * anchor.scale;
    let offset = bottom_offset * anchor.scale;
    let x = anchor.area.position.x
        + ((f64::from(anchor.area.size.width) - card_w) / 2.0).round() as i32;
    let y = anchor.area.position.y
        + (f64::from(anchor.area.size.height) - card_h - offset).round() as i32;
    tauri::PhysicalPosition::new(x, y)
}

fn apply_geometry(
    window: &WebviewWindow,
    config: &crate::AskCardConfig,
    height: f64,
    placement: CardPlacement,
) {
    let height = clamp_height(height, config);
    platform::apply_geometry(window, config.width, height, placement);
}

/// Created hidden at startup on the main thread. Cursor events stay enabled and `accept_first_mouse`
/// delivers clicks on an inactive card directly to the webview; on macOS the webview is hosted in
/// a non-activating `NSPanel` with native panel shadow, while Windows and Linux keep frameless
/// transparent shadow disabled to avoid native border/corner conflicts and unsupported hints.
pub(crate) fn create(app: &AppHandle) -> tauri::Result<()> {
    let config = config();
    let window = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("ask-card.html".into()))
        .title("VoiceDeck")
        .inner_size(config.width, config.min_height)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .resizable(false)
        .maximizable(false)
        .always_on_top(true)
        .visible_on_all_workspaces(true)
        .skip_taskbar(true)
        .accept_first_mouse(true)
        .focused(false)
        .focusable(false)
        .visible(false)
        .build()?;
    platform::configure(&window, config.width, config.min_height)
}

fn show_window(app: &AppHandle, session_id: u64, config: crate::AskCardConfig) {
    if with_state(|state| state.active_session_id() == Some(session_id)) {
        crate::dictation::set_dismiss_escape(app, true);
    } else {
        return;
    }
    let app = app.clone();
    let _ = app.clone().run_on_main_thread(move || {
        let Some(window) = app.get_webview_window(LABEL) else {
            return;
        };
        let Some(geometry) = with_state(|state| state.geometry_for_session(session_id)) else {
            return;
        };
        let placement = if geometry.user_positioned {
            CardPlacement::UserPositioned
        } else {
            let anchor = geometry.anchor.or_else(|| {
                let resolved = target_work_area(&window);
                with_state(|state| state.set_anchor_for_session(session_id, resolved));
                resolved
            });
            CardPlacement::Anchored {
                anchor,
                bottom_offset: config.bottom_offset,
            }
        };
        apply_geometry(&window, &config, geometry.height, placement);
        platform::show(&window);
    });
}

fn hide_window(app: &AppHandle, session_id: u64) {
    if with_state(|state| state.is_hidden_session(session_id)) {
        crate::dictation::set_dismiss_escape(app, false);
    } else {
        return;
    }
    let app = app.clone();
    let _ = app.clone().run_on_main_thread(move || {
        if !with_state(|state| state.is_hidden_session(session_id)) {
            return;
        }
        if let Some(window) = app.get_webview_window(LABEL) {
            platform::hide(&window);
        }
    });
}

pub(crate) fn show_thinking(app: &AppHandle, question: String) {
    let config = config();
    let (view, session_id) = with_state(|state| {
        let view = state.apply_thinking(question);
        let session_id = state.prepare_show(&config, true);
        (view, session_id)
    });
    let _ = app.emit_to(LABEL, EVENT, view);
    show_window(app, session_id, config);
}

pub(crate) fn append_delta(app: &AppHandle, delta: &str) {
    if let Some(view) = with_state(|state| state.apply_delta(delta)) {
        let _ = app.emit_to(LABEL, EVENT, view);
    }
}

pub(crate) fn show_done(app: &AppHandle, question: String, answer: String, truncated: bool) {
    let config = config();
    let (view, session_id) = with_state(|state| {
        let view = state.apply_done(question, answer, truncated);
        let session_id = state.prepare_show(&config, false);
        (view, session_id)
    });
    let _ = app.emit_to(LABEL, EVENT, view);
    show_window(app, session_id, config);
}

pub(crate) fn show_error(
    app: &AppHandle,
    question: String,
    problem: Problem,
    can_open_settings: bool,
) {
    let config = config();
    let (view, session_id) = with_state(|state| {
        let view = state.apply_error(question, problem, can_open_settings);
        let session_id = state.prepare_show(&config, false);
        (view, session_id)
    });
    let _ = app.emit_to(LABEL, EVENT, view);
    show_window(app, session_id, config);
}

pub(crate) fn hide(app: &AppHandle) {
    let (view, _, session_id) = with_state(CardState::apply_hidden);
    let _ = app.emit_to(LABEL, EVENT, view);
    hide_window(app, session_id);
}

/// Returns the latest state snapshot once the ask-card page has mounted its event listener.
#[tauri::command]
pub(crate) fn ask_card_ready() -> AskCardView {
    with_state(|state| state.view.clone())
}

/// Hides the floating card; if an answer is still streaming, cancels the in-flight request.
#[tauri::command]
pub(crate) fn hide_ask_card(app: AppHandle) {
    let (view, was_generating, session_id) = with_state(CardState::apply_hidden);
    let _ = app.emit_to(LABEL, EVENT, view);
    hide_window(&app, session_id);
    if was_generating {
        crate::dictation::cancel_if_active(&app);
    }
}

/// Resizes the card vertically within configured bounds: anchored to the bottom edge until the
/// user drags it, and pinned to its dragged top-left corner (clamped to screen bounds) for the
/// rest of the current show.
#[tauri::command]
pub(crate) fn resize_ask_card(app: AppHandle, height: f64) {
    let config = config();
    let action = with_state(|state| state.prepare_resize(height, &config));
    match action {
        ResizeAction::None => {}
        ResizeAction::RefreshShadow { session_id } => {
            let _ = app.run_on_main_thread(move || {
                if with_state(|state| state.geometry_for_session(session_id)).is_some() {
                    platform::invalidate_shadow();
                }
            });
        }
        ResizeAction::ApplyGeometry { session_id } => {
            let app_handle = app.clone();
            let _ = app.run_on_main_thread(move || {
                let Some(window) = app_handle.get_webview_window(LABEL) else {
                    return;
                };
                let Some(geometry) = with_state(|state| state.geometry_for_session(session_id))
                else {
                    return;
                };
                let placement = if geometry.user_positioned {
                    CardPlacement::UserPositioned
                } else {
                    let anchor = geometry.anchor.or_else(|| {
                        let resolved = target_work_area(&window);
                        with_state(|state| state.set_anchor_for_session(session_id, resolved));
                        resolved
                    });
                    CardPlacement::Anchored {
                        anchor,
                        bottom_offset: config.bottom_offset,
                    }
                };
                apply_geometry(&window, &config, geometry.height, placement);
            });
        }
    }
}

/// Starts a native window drag from the card header without activating the application or taking
/// focus from the foreground window.
#[tauri::command]
pub(crate) fn start_ask_card_drag(app: AppHandle) {
    let Some(session_id) = with_state(|state| state.active_session_id()) else {
        return;
    };
    let begin = move |app: &AppHandle| {
        let Some(window) = app.get_webview_window(LABEL) else {
            return;
        };
        let Some(previous_positioned) = with_state(|state| state.begin_drag(session_id)) else {
            return;
        };
        if !platform::start_drag(&window) {
            with_state(|state| state.rollback_drag(session_id, previous_positioned));
        }
    };
    #[cfg(target_os = "macos")]
    if objc2_foundation::MainThreadMarker::new().is_some() {
        begin(&app);
        return;
    }
    let app_handle = app.clone();
    let _ = app.run_on_main_thread(move || begin(&app_handle));
}

/// Copies answer or question text through the platform background clipboard without requiring
/// webview focus.
#[tauri::command]
pub(crate) fn copy_ask_card_text(app: AppHandle, text: String) -> Result<(), Problem> {
    crate::dictation::copy_text(&app, &text)
}

/// Hides the card, reveals the main window, and asks it to open a whitelisted settings section.
#[tauri::command]
pub(crate) fn open_ask_settings(app: AppHandle, section: String) {
    let target = section.trim().to_owned();
    if !ALLOWED_SETTINGS_SECTIONS.contains(&target.as_str()) {
        return;
    }
    hide(&app);
    crate::show_main_window(&app);
    let _ = app.emit_to(
        crate::MAIN_WINDOW,
        OPEN_SETTINGS_EVENT,
        OpenSettingsPayload { section: target },
    );
}

#[cfg(test)]
mod tests;
