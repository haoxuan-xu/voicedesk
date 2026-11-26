use tauri::{Monitor, WebviewWindow};
use windows_sys::Win32::Foundation::RECT;
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowRect};

use super::{rect_center, resolve_foreground_or_cursor_monitor};

/// Prefers the monitor hosting the current foreground window and falls back to the pointer monitor.
/// Both foreground window rects and cursor coordinates are in physical screen pixels on Windows.
pub(super) fn active_monitor(window: &WebviewWindow) -> Option<Monitor> {
    let cursor = match window.cursor_position() {
        Ok(point) => Some((point.x, point.y)),
        Err(error) => {
            log::debug!("Could not read cursor position for active monitor: {error}");
            None
        }
    };
    resolve_foreground_or_cursor_monitor(foreground_window_center(), cursor, |x, y| {
        window.monitor_from_point(x, y).ok().flatten()
    })
}

pub(super) fn top_safe_inset(_monitor: &Monitor) -> f64 {
    0.0
}

fn foreground_window_center() -> Option<(f64, f64)> {
    // SAFETY: Win32 read-only query of the foreground window bounding rectangle.
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return None;
        }
        let mut rect = RECT {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        if GetWindowRect(hwnd, &mut rect) == 0 {
            return None;
        }
        rect_center(rect.left, rect.top, rect.right, rect.bottom)
    }
}
