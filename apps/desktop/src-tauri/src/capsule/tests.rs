use tauri::{PhysicalPosition, PhysicalRect, PhysicalSize};

use crate::active_monitor::{MonitorSource, MonitorWorkArea, select_target_monitor};

use super::*;

fn work_area(x: i32, y: i32, width: u32, height: u32, scale: f64) -> MonitorWorkArea {
    MonitorWorkArea {
        area: PhysicalRect {
            position: PhysicalPosition::new(x, y),
            size: PhysicalSize::new(width, height),
        },
        scale,
        screen_top: f64::from(y) / scale,
        top_safe_inset: 0.0,
    }
}

#[test]
fn centres_horizontally_above_work_area_bottom_at_unit_scale() {
    let config = crate::CapsuleConfig {
        width: 2.0,
        height: 1.0,
        bottom_offset: 1.0,
        top_offset: 1.0,
        level_interval_ms: 1,
    };
    let anchor = work_area(0, 0, 4, 4, 1.0);
    let pos = position_in_work_area(anchor, &config, OverlayPosition::Bottom);
    assert_eq!(pos.x, 1.0);
    assert_eq!(pos.y, 2.0);
}

#[test]
fn accounts_for_scale_factor_and_work_area_origin() {
    let config = crate::CapsuleConfig {
        width: 2.0,
        height: 1.0,
        bottom_offset: 1.0,
        top_offset: 1.0,
        level_interval_ms: 1,
    };
    let anchor = work_area(2, 4, 8, 8, 2.0);
    let pos = position_in_work_area(anchor, &config, OverlayPosition::Bottom);
    assert_eq!(pos.x, 2.0);
    assert_eq!(pos.y, 4.0);
}

#[test]
fn positions_product_capsule_within_scaled_work_area() {
    let config = config();
    let logical_width = config.width * 2.0;
    let logical_height = (config.height + config.bottom_offset) * 2.0;
    let anchor = work_area(
        0,
        0,
        (logical_width * 2.0) as u32,
        (logical_height * 2.0) as u32,
        2.0,
    );
    let pos = position_in_work_area(anchor, &config, OverlayPosition::Bottom);
    assert_eq!(pos.x, config.width / 2.0);
    assert_eq!(pos.y, config.height + config.bottom_offset);

    let win_secondary = work_area(2880, 0, 1920, 1040, 1.5);
    let phys_bottom =
        physical_position_in_work_area(win_secondary, &config, OverlayPosition::Bottom);
    assert_eq!(
        phys_bottom.x,
        2880 + ((1920.0 - config.width * 1.5) / 2.0).round() as i32
    );
    assert_eq!(
        phys_bottom.y,
        (1040.0 - (config.height + config.bottom_offset) * 1.5).round() as i32
    );

    let win_top_taskbar = work_area(2880, 60, 1920, 1020, 1.5);
    let phys_top = physical_position_in_work_area(win_top_taskbar, &config, OverlayPosition::Top);
    assert_eq!(phys_top.x, phys_bottom.x);
    assert_eq!(phys_top.y, 60 + (config.top_offset * 1.5).round() as i32);
}

#[test]
fn top_position_clears_menu_bar_and_macos_notch_even_when_menu_bar_auto_hides() {
    let config = config();

    let with_menu_bar = MonitorWorkArea {
        area: PhysicalRect {
            position: PhysicalPosition::new(0, 76),
            size: PhysicalSize::new(3024, 1888),
        },
        scale: 2.0,
        screen_top: 0.0,
        top_safe_inset: 32.0,
    };
    let pos = position_in_work_area(with_menu_bar, &config, OverlayPosition::Top);
    assert_eq!(pos.x, (1512.0 - config.width) / 2.0);
    assert_eq!(pos.y, 38.0 + config.top_offset);

    let hidden_menu_bar = MonitorWorkArea {
        area: PhysicalRect {
            position: PhysicalPosition::new(0, 0),
            size: PhysicalSize::new(3024, 1964),
        },
        scale: 2.0,
        screen_top: 0.0,
        top_safe_inset: 32.0,
    };
    let pos_hidden = position_in_work_area(hidden_menu_bar, &config, OverlayPosition::Top);
    assert_eq!(pos_hidden.x, (1512.0 - config.width) / 2.0);
    assert_eq!(pos_hidden.y, 32.0 + config.top_offset);

    let above_display = MonitorWorkArea {
        area: PhysicalRect {
            position: PhysicalPosition::new(0, -1055),
            size: PhysicalSize::new(1920, 1055),
        },
        scale: 1.0,
        screen_top: -1080.0,
        top_safe_inset: 0.0,
    };
    let pos_above = position_in_work_area(above_display, &config, OverlayPosition::Top);
    assert_eq!(pos_above.x, (1920.0 - config.width) / 2.0);
    assert_eq!(pos_above.y, -1055.0 + config.top_offset);
}

#[test]
fn overlay_position_parses_bottom_and_top_and_rejects_unknown() {
    assert_eq!(
        "bottom".parse::<OverlayPosition>().unwrap(),
        OverlayPosition::Bottom
    );
    assert_eq!(
        "top".parse::<OverlayPosition>().unwrap(),
        OverlayPosition::Top
    );
    assert_eq!(OverlayPosition::Bottom.as_str(), "bottom");
    assert_eq!(OverlayPosition::Top.as_str(), "top");
    assert!("left".parse::<OverlayPosition>().is_err());
    assert!("".parse::<OverlayPosition>().is_err());
}

#[test]
fn selects_active_secondary_monitor_over_primary() {
    struct TwoMonitors;
    impl MonitorSource for TwoMonitors {
        type Monitor = &'static str;
        fn active_monitor(&self) -> Option<&'static str> {
            Some("secondary")
        }
        fn current_monitor(&self) -> Option<&'static str> {
            Some("primary")
        }
        fn primary_monitor(&self) -> Option<&'static str> {
            Some("primary")
        }
        fn first_available_monitor(&self) -> Option<&'static str> {
            Some("fallback")
        }
    }
    assert_eq!(select_target_monitor(&TwoMonitors), Some("secondary"));
}
