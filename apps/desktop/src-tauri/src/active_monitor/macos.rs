use objc2_app_kit::NSScreen;
use objc2_foundation::MainThreadMarker;
use tauri::{Monitor, WebviewWindow};

use super::{
    MacosScreenGeometry, match_macos_top_safe_inset, resolve_scaled_cursor_monitor, sanitize_scale,
};

/// `cursor_position()` returns coordinates scaled by the primary display scale, whereas
/// `monitor_from_point` expects logical points.
pub(super) fn active_monitor(window: &WebviewWindow) -> Option<Monitor> {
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

/// Reads the display's hardware top safe-area inset (notch height) on macOS so top-edge overlays
/// stay below the camera housing even when the menu bar auto-hides or in full-screen spaces.
pub(super) fn top_safe_inset(monitor: &Monitor) -> f64 {
    let Some(mtm) = MainThreadMarker::new() else {
        return 0.0;
    };
    let ns_screens = NSScreen::screens(mtm);
    let Some(main_screen) = ns_screens.firstObject() else {
        return 0.0;
    };
    let main_height = main_screen.frame().size.height;
    let geometries: Vec<MacosScreenGeometry> = ns_screens
        .iter()
        .map(|screen| {
            let frame = screen.frame();
            MacosScreenGeometry {
                cocoa_x: frame.origin.x,
                cocoa_y: frame.origin.y,
                width: frame.size.width,
                height: frame.size.height,
                safe_area_top: screen.safeAreaInsets().top,
            }
        })
        .collect();
    let scale = sanitize_scale(monitor.scale_factor());
    let target_x = f64::from(monitor.position().x) / scale;
    let target_y = f64::from(monitor.position().y) / scale;
    let target_w = f64::from(monitor.size().width) / scale;
    let target_h = f64::from(monitor.size().height) / scale;
    match_macos_top_safe_inset(
        target_x,
        target_y,
        target_w,
        target_h,
        main_height,
        &geometries,
    )
}
