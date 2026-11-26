//! The capsule: a small window at the bottom of the screen that shows dictation is listening or
//! transcribing. It never takes focus, so text keeps going to the app being typed in.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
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
    use tauri::WebviewWindow;

    use crate::active_monitor::MonitorWorkArea;

    use super::position_in_work_area;

    pub(super) fn configure(window: &WebviewWindow) -> tauri::Result<()> {
        window.set_ignore_cursor_events(true)
    }

    pub(super) fn apply_position(
        window: &WebviewWindow,
        anchor: MonitorWorkArea,
        config: &crate::CapsuleConfig,
        position: super::OverlayPosition,
    ) {
        let pos = position_in_work_area(anchor, config, position);
        if let Err(error) = window.set_position(pos) {
            log::warn!("Could not position the capsule window: {error}");
        }
    }

    pub(super) fn show(window: &WebviewWindow) {
        let _ = window.show();
    }

    pub(super) fn hide(window: &WebviewWindow) {
        let _ = window.hide();
    }
}

use std::str::FromStr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

use dictation_types::{AppError, InputLevel};
#[cfg(any(not(windows), test))]
use tauri::LogicalPosition;
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

use crate::active_monitor::{MonitorWorkArea, target_work_area};

pub(crate) const LABEL: &str = "capsule";

/// Screen edge where the floating recording capsule appears.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OverlayPosition {
    Bottom,
    Top,
}

impl OverlayPosition {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Bottom => "bottom",
            Self::Top => "top",
        }
    }
}

impl FromStr for OverlayPosition {
    type Err = AppError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "bottom" => Ok(Self::Bottom),
            "top" => Ok(Self::Top),
            other => Err(AppError::validation(format!(
                "unknown overlay position '{other}'"
            ))),
        }
    }
}

/// Changes whenever sending the level starts or stops, so a thread from an earlier recording
/// ends instead of sending alongside the new one.
static LEVEL_ROUND: AtomicU64 = AtomicU64::new(0);

fn config() -> crate::CapsuleConfig {
    crate::app_config().capsule
}

#[cfg(any(not(windows), test))]
fn position_in_work_area(
    anchor: MonitorWorkArea,
    config: &crate::CapsuleConfig,
    position: OverlayPosition,
) -> LogicalPosition<f64> {
    let left = f64::from(anchor.area.position.x) / anchor.scale;
    let work_top = f64::from(anchor.area.position.y) / anchor.scale;
    let width = f64::from(anchor.area.size.width) / anchor.scale;
    let height = f64::from(anchor.area.size.height) / anchor.scale;
    let x = left + (width - config.width) / 2.0;
    let y = match position {
        OverlayPosition::Bottom => work_top + height - config.height - config.bottom_offset,
        OverlayPosition::Top => {
            let safe_top = work_top.max(anchor.screen_top + anchor.top_safe_inset.max(0.0));
            safe_top + config.top_offset
        }
    };
    LogicalPosition::new(x, y)
}

#[cfg(any(windows, test))]
fn physical_position_in_work_area(
    anchor: MonitorWorkArea,
    config: &crate::CapsuleConfig,
    position: OverlayPosition,
) -> tauri::PhysicalPosition<i32> {
    let capsule_w = config.width * anchor.scale;
    let capsule_h = config.height * anchor.scale;
    let x = anchor.area.position.x
        + ((f64::from(anchor.area.size.width) - capsule_w) / 2.0).round() as i32;
    let y = match position {
        OverlayPosition::Bottom => {
            let offset = config.bottom_offset * anchor.scale;
            anchor.area.position.y
                + (f64::from(anchor.area.size.height) - capsule_h - offset).round() as i32
        }
        OverlayPosition::Top => {
            let safe_top_px = f64::from(anchor.area.position.y)
                .max((anchor.screen_top + anchor.top_safe_inset.max(0.0)) * anchor.scale);
            (safe_top_px + config.top_offset * anchor.scale).round() as i32
        }
    };
    tauri::PhysicalPosition::new(x, y)
}

/// Created hidden at startup, on the main thread.
pub(crate) fn create(app: &AppHandle) -> tauri::Result<()> {
    let config = config();
    let window = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("capsule.html".into()))
        .title("VoiceDeck")
        .inner_size(config.width, config.height)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .resizable(false)
        .always_on_top(true)
        .visible_on_all_workspaces(true)
        .skip_taskbar(true)
        .focused(false)
        .focusable(false)
        .visible(false)
        .build()?;
    platform::configure(&window)
}

/// Puts the capsule in front on the user's active screen at `position` without making it, or the
/// app, active.
pub(crate) fn show(app: &AppHandle, position: OverlayPosition) {
    let app = app.clone();
    let _ = app.clone().run_on_main_thread(move || {
        let Some(window) = app.get_webview_window(LABEL) else {
            return;
        };
        let config = config();
        if let Some(anchor) = target_work_area(&window) {
            platform::apply_position(&window, anchor, &config, position);
        }
        platform::show(&window);
    });
}

pub(crate) fn hide(app: &AppHandle) {
    stop_following_level();
    let app = app.clone();
    let _ = app.clone().run_on_main_thread(move || {
        if let Some(window) = app.get_webview_window(LABEL) {
            platform::hide(&window);
        }
    });
}

/// Sends how loud the input is to the capsule, on `capsule-level`, until recording stops.
pub(crate) fn follow_level(app: &AppHandle, level: InputLevel) {
    let round = LEVEL_ROUND.fetch_add(1, Ordering::SeqCst) + 1;
    let interval = Duration::from_millis(config().level_interval_ms);
    let app = app.clone();
    thread::spawn(move || {
        while LEVEL_ROUND.load(Ordering::SeqCst) == round {
            let _ = app.emit_to(LABEL, "capsule-level", level.get());
            thread::sleep(interval);
        }
    });
}

pub(crate) fn stop_following_level() {
    LEVEL_ROUND.fetch_add(1, Ordering::SeqCst);
}

/// The capsule asks to go once its last notice has been shown.
#[tauri::command]
pub(crate) fn hide_capsule(app: AppHandle) {
    hide(&app);
}

#[cfg(test)]
mod tests;
