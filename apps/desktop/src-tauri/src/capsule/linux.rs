use tauri::WebviewWindow;

use crate::active_monitor::MonitorWorkArea;

use super::{OverlayPosition, position_in_work_area};

pub(super) fn configure(_window: &WebviewWindow) -> tauri::Result<()> {
    Ok(())
}

pub(super) fn apply_position(
    window: &WebviewWindow,
    anchor: MonitorWorkArea,
    config: &crate::CapsuleConfig,
    position: OverlayPosition,
) {
    let pos = position_in_work_area(anchor, config, position);
    if let Err(error) = window.set_position(pos) {
        log::warn!("Could not position the capsule window: {error}");
    }
}

pub(super) fn show(window: &WebviewWindow) {
    let _ = window.show();
    let _ = window.set_ignore_cursor_events(true);
}

pub(super) fn hide(window: &WebviewWindow) {
    let _ = window.hide();
}
