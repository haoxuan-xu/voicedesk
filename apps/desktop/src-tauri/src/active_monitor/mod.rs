//! Resolves the display the user is currently working on (foreground window or pointer monitor),
//! shared by the recording capsule and the floating Ask anything answer card.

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
    use tauri::{Monitor, WebviewWindow};

    pub(super) fn active_monitor(_window: &WebviewWindow) -> Option<Monitor> {
        None
    }

    pub(super) fn top_safe_inset(_monitor: &Monitor) -> f64 {
        0.0
    }
}

#[cfg(any(target_os = "linux", test))]
use std::ffi::OsStr;

use tauri::{Monitor, PhysicalRect, WebviewWindow};

#[derive(Debug, Clone, Copy)]
pub(crate) struct MonitorWorkArea {
    pub(crate) area: PhysicalRect<i32, u32>,
    pub(crate) scale: f64,
    /// Full display top edge in top-left logical coordinates.
    pub(crate) screen_top: f64,
    /// Hardware top safe-area inset in logical points (e.g. macOS display notch height).
    pub(crate) top_safe_inset: f64,
}

impl MonitorWorkArea {
    pub(crate) fn from_monitor(monitor: &Monitor) -> Self {
        let scale = sanitize_scale(monitor.scale_factor());
        Self {
            area: *monitor.work_area(),
            scale,
            screen_top: f64::from(monitor.position().y) / scale,
            top_safe_inset: platform::top_safe_inset(monitor),
        }
    }
}

pub(crate) trait MonitorSource {
    type Monitor;

    fn active_monitor(&self) -> Option<Self::Monitor>;
    fn current_monitor(&self) -> Option<Self::Monitor>;
    fn primary_monitor(&self) -> Option<Self::Monitor>;
    fn first_available_monitor(&self) -> Option<Self::Monitor>;
}

struct WindowMonitorSource<'a>(&'a WebviewWindow);

impl MonitorSource for WindowMonitorSource<'_> {
    type Monitor = Monitor;

    fn active_monitor(&self) -> Option<Monitor> {
        platform::active_monitor(self.0)
    }

    fn current_monitor(&self) -> Option<Monitor> {
        self.0.current_monitor().ok().flatten()
    }

    fn primary_monitor(&self) -> Option<Monitor> {
        self.0.primary_monitor().ok().flatten()
    }

    fn first_available_monitor(&self) -> Option<Monitor> {
        self.0.available_monitors().ok()?.into_iter().next()
    }
}

/// Picks the display the user is currently working on, falling back through the window's current
/// monitor, the primary monitor, and the first available monitor.
pub(crate) fn select_target_monitor<S: MonitorSource>(source: &S) -> Option<S::Monitor> {
    source
        .active_monitor()
        .or_else(|| source.current_monitor())
        .or_else(|| source.primary_monitor())
        .or_else(|| source.first_available_monitor())
}

pub(crate) fn target_monitor(window: &WebviewWindow) -> Option<Monitor> {
    select_target_monitor(&WindowMonitorSource(window))
}

pub(crate) fn target_work_area(window: &WebviewWindow) -> Option<MonitorWorkArea> {
    target_monitor(window).map(|monitor| MonitorWorkArea::from_monitor(&monitor))
}

pub(crate) fn sanitize_scale(scale: f64) -> f64 {
    if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    }
}

#[cfg(any(target_os = "macos", target_os = "linux", test))]
pub(super) fn resolve_scaled_cursor_monitor<M>(
    cursor: Option<(f64, f64)>,
    primary_scale: Option<f64>,
    monitor_from_point: impl FnOnce(f64, f64) -> Option<M>,
) -> Option<M> {
    let (x, y) = cursor?;
    if !x.is_finite() || !y.is_finite() {
        return None;
    }
    let scale = primary_scale.map(sanitize_scale).unwrap_or(1.0);
    monitor_from_point(x / scale, y / scale)
}

#[cfg(any(windows, test))]
pub(super) fn rect_center(left: i32, top: i32, right: i32, bottom: i32) -> Option<(f64, f64)> {
    let width = i64::from(right) - i64::from(left);
    let height = i64::from(bottom) - i64::from(top);
    if width <= 0 || height <= 0 {
        return None;
    }
    let cx = f64::from(left) + (width as f64) / 2.0;
    let cy = f64::from(top) + (height as f64) / 2.0;
    Some((cx, cy))
}

#[cfg(any(windows, test))]
pub(super) fn resolve_foreground_or_cursor_monitor<M>(
    foreground_center: Option<(f64, f64)>,
    cursor: Option<(f64, f64)>,
    mut monitor_from_point: impl FnMut(f64, f64) -> Option<M>,
) -> Option<M> {
    if let Some((cx, cy)) = foreground_center
        && cx.is_finite()
        && cy.is_finite()
        && let Some(monitor) = monitor_from_point(cx, cy)
    {
        return Some(monitor);
    }
    let (x, y) = cursor?;
    if !x.is_finite() || !y.is_finite() {
        return None;
    }
    monitor_from_point(x, y)
}

#[cfg(any(target_os = "linux", test))]
pub(super) fn is_wayland_env(
    wayland_display: Option<&OsStr>,
    xdg_session_type: Option<&str>,
) -> bool {
    wayland_display.is_some_and(|value| !value.is_empty())
        || xdg_session_type.is_some_and(|kind| kind.eq_ignore_ascii_case("wayland"))
}

#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, Copy)]
pub(super) struct MacosScreenGeometry {
    pub(super) cocoa_x: f64,
    pub(super) cocoa_y: f64,
    pub(super) width: f64,
    pub(super) height: f64,
    pub(super) safe_area_top: f64,
}

/// Finds the `NSScreen` matching a Tauri `Monitor`'s top-left logical frame and returns its top
/// safe-area inset (notch height on notched Macs, `0.0` elsewhere).
#[cfg(any(target_os = "macos", test))]
pub(super) fn match_macos_top_safe_inset(
    target_x: f64,
    target_y: f64,
    target_w: f64,
    target_h: f64,
    main_screen_height: f64,
    screens: &[MacosScreenGeometry],
) -> f64 {
    if !main_screen_height.is_finite() || main_screen_height <= 0.0 {
        return 0.0;
    }
    screens
        .iter()
        .find(|screen| {
            let top_left_y = main_screen_height - (screen.cocoa_y + screen.height);
            (screen.cocoa_x - target_x).abs() <= 1.0
                && (top_left_y - target_y).abs() <= 1.0
                && (screen.width - target_w).abs() <= 1.0
                && (screen.height - target_h).abs() <= 1.0
        })
        .map(|screen| {
            if screen.safe_area_top.is_finite() && screen.safe_area_top > 0.0 {
                screen.safe_area_top
            } else {
                0.0
            }
        })
        .unwrap_or(0.0)
}

#[cfg(test)]
mod tests;
