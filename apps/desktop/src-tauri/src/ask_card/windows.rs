use tauri::{LogicalSize, WebviewWindow};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    HWND_TOPMOST, SW_HIDE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SetWindowPos,
    ShowWindow,
};

use super::{CardPlacement, clamped_top_left_y, physical_position_in_work_area};

pub(super) fn configure(_window: &WebviewWindow, _width: f64, _height: f64) -> tauri::Result<()> {
    Ok(())
}

pub(super) fn apply_geometry(
    window: &WebviewWindow,
    width: f64,
    height: f64,
    placement: CardPlacement,
) {
    let _ = window.set_size(LogicalSize::new(width, height));
    match placement {
        CardPlacement::Anchored {
            anchor: Some(anchor),
            bottom_offset,
        } => {
            let pos = physical_position_in_work_area(anchor, width, height, bottom_offset);
            let _ = window.set_position(pos);
        }
        CardPlacement::Anchored { anchor: None, .. } | CardPlacement::UserPositioned => {
            if let (Ok(pos), Ok(Some(monitor))) =
                (window.outer_position(), window.current_monitor())
            {
                let scale = monitor.scale_factor();
                if scale.is_finite() && scale > 0.0 {
                    let area = monitor.work_area();
                    if let Some(new_y) = clamped_top_left_y(
                        f64::from(pos.y),
                        height * scale,
                        f64::from(area.position.y),
                        f64::from(area.size.height),
                    ) {
                        let _ = window.set_position(tauri::PhysicalPosition::new(
                            pos.x,
                            new_y.round() as i32,
                        ));
                    }
                }
            }
        }
    }
}

/// Shows the card topmost without activating it or calling `set_focus` (which injects Alt keys).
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

pub(super) fn invalidate_shadow() {}

pub(super) fn start_drag(window: &WebviewWindow) -> bool {
    window.start_dragging().is_ok()
}
