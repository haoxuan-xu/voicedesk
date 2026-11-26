use tauri::{Monitor, WebviewWindow};

use super::{is_wayland_env, resolve_scaled_cursor_monitor};

fn is_wayland_session() -> bool {
    let wayland_display = std::env::var_os("WAYLAND_DISPLAY");
    let session_type = std::env::var("XDG_SESSION_TYPE").ok();
    is_wayland_env(wayland_display.as_deref(), session_type.as_deref())
}

/// On X11, returns the monitor containing the pointer (converting physical cursor coordinates
/// back to GDK logical coordinates expected by `monitor_from_point`). On Wayland, cursor
/// position cannot be queried globally so placement falls back to the compositor.
pub(super) fn active_monitor(window: &WebviewWindow) -> Option<Monitor> {
    if is_wayland_session() {
        return None;
    }
    let cursor = match window.cursor_position() {
        Ok(point) => Some((point.x, point.y)),
        Err(error) => {
            log::debug!("Could not read cursor position for active monitor: {error}");
            None
        }
    };
    let primary_scale = window
        .primary_monitor()
        .ok()
        .flatten()
        .map(|monitor| monitor.scale_factor());
    resolve_scaled_cursor_monitor(cursor, primary_scale, |x, y| {
        window.monitor_from_point(x, y).ok().flatten()
    })
}

pub(super) fn top_safe_inset(_monitor: &Monitor) -> f64 {
    0.0
}
