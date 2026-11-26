use tauri::WebviewWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    HWND_TOPMOST, SW_HIDE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SetWindowPos,
    ShowWindow,
};

use crate::active_monitor::MonitorWorkArea;

use super::{OverlayPosition, physical_position_in_work_area};

pub(super) fn configure(window: &WebviewWindow) -> tauri::Result<()> {
    window.set_ignore_cursor_events(true)
}

pub(super) fn apply_position(
    window: &WebviewWindow,
    anchor: MonitorWorkArea,
    config: &crate::CapsuleConfig,
    position: OverlayPosition,
) {
    let pos = physical_position_in_work_area(anchor, config, position);
    if let Err(error) = window.set_position(pos) {
        log::warn!("Could not position the capsule window: {error}");
    }
}

pub(super) fn show(window: &WebviewWindow) {
    if let Ok(hwnd) = window.hwnd() {
        // SAFETY: the handle belongs to the live window and this runs on the main thread.
        unsafe {
            SetWindowPos(
                hwnd.0,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
    }
    let _ = window.set_skip_taskbar(true);
}

pub(super) fn hide(window: &WebviewWindow) {
    if let Ok(hwnd) = window.hwnd() {
        // SAFETY: the handle belongs to the live window and this runs on the main thread.
        unsafe {
            ShowWindow(hwnd.0, SW_HIDE);
        }
    }
}
