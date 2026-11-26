use tauri::{LogicalPosition, LogicalSize, WebviewWindow};

use super::{CardPlacement, clamped_top_left_y, position_in_work_area};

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
            let pos = position_in_work_area(anchor, width, height, bottom_offset);
            let _ = window.set_position(pos);
        }
        CardPlacement::Anchored { anchor: None, .. } | CardPlacement::UserPositioned => {
            if let (Ok(pos), Ok(Some(monitor))) =
                (window.outer_position(), window.current_monitor())
            {
                let mon_scale = monitor.scale_factor();
                let win_scale = window.scale_factor().unwrap_or(mon_scale);
                if mon_scale.is_finite()
                    && mon_scale > 0.0
                    && win_scale.is_finite()
                    && win_scale > 0.0
                {
                    let area = monitor.work_area();
                    if let Some(new_y) = clamped_top_left_y(
                        f64::from(pos.y) / win_scale,
                        height,
                        f64::from(area.position.y) / mon_scale,
                        f64::from(area.size.height) / mon_scale,
                    ) {
                        let _ = window.set_position(LogicalPosition::new(
                            f64::from(pos.x) / win_scale,
                            new_y,
                        ));
                    }
                }
            }
        }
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
