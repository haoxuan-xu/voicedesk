use objc2_app_kit::{NSStatusWindowLevel, NSWindow, NSWindowCollectionBehavior};
use tauri::WebviewWindow;

use crate::active_monitor::MonitorWorkArea;

use super::{OverlayPosition, position_in_work_area};

pub(super) fn configure(window: &WebviewWindow) -> tauri::Result<()> {
    window.set_ignore_cursor_events(true)?;
    let ns_window = window.ns_window()? as *const NSWindow;
    // SAFETY: the pointer is the live window just created, used on the main thread.
    let ns_window = unsafe { &*ns_window };
    ns_window.setLevel(NSStatusWindowLevel);
    ns_window.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary
            | NSWindowCollectionBehavior::Stationary,
    );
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
    if let Ok(ns_window) = window.ns_window() {
        // SAFETY: the window is alive and this runs on the main thread.
        unsafe { &*(ns_window as *const NSWindow) }.orderFrontRegardless();
    }
}

pub(super) fn hide(window: &WebviewWindow) {
    if let Ok(ns_window) = window.ns_window() {
        // SAFETY: the window is alive and this runs on the main thread.
        unsafe { &*(ns_window as *const NSWindow) }.orderOut(None);
    }
}
