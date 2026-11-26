use std::ffi::OsStr;

use super::*;

struct FakeSource {
    active: Option<&'static str>,
    current: Option<&'static str>,
    primary: Option<&'static str>,
    first_available: Option<&'static str>,
}

impl MonitorSource for FakeSource {
    type Monitor = &'static str;

    fn active_monitor(&self) -> Option<&'static str> {
        self.active
    }

    fn current_monitor(&self) -> Option<&'static str> {
        self.current
    }

    fn primary_monitor(&self) -> Option<&'static str> {
        self.primary
    }

    fn first_available_monitor(&self) -> Option<&'static str> {
        self.first_available
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ScreenRect {
    id: &'static str,
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

impl ScreenRect {
    fn contains(&self, x: f64, y: f64) -> bool {
        x >= f64::from(self.left)
            && x < f64::from(self.right)
            && y >= f64::from(self.top)
            && y < f64::from(self.bottom)
    }
}

fn find_screen(screens: &[ScreenRect], x: f64, y: f64) -> Option<&'static str> {
    screens
        .iter()
        .find(|screen| screen.contains(x, y))
        .map(|screen| screen.id)
}

#[test]
fn select_target_monitor_prefers_active_then_current_then_primary_then_available() {
    assert_eq!(
        select_target_monitor(&FakeSource {
            active: Some("secondary"),
            current: Some("current"),
            primary: Some("primary"),
            first_available: Some("first"),
        }),
        Some("secondary")
    );
    assert_eq!(
        select_target_monitor(&FakeSource {
            active: None,
            current: Some("current"),
            primary: Some("primary"),
            first_available: Some("first"),
        }),
        Some("current")
    );
    assert_eq!(
        select_target_monitor(&FakeSource {
            active: None,
            current: None,
            primary: Some("primary"),
            first_available: Some("first"),
        }),
        Some("primary")
    );
    assert_eq!(
        select_target_monitor(&FakeSource {
            active: None,
            current: None,
            primary: None,
            first_available: Some("first"),
        }),
        Some("first")
    );
    assert_eq!(
        select_target_monitor(&FakeSource {
            active: None,
            current: None,
            primary: None,
            first_available: None,
        }),
        None
    );
}

#[test]
fn scaled_cursor_monitor_maps_pointer_across_mixed_dpi_displays_and_guards_bad_scales() {
    let screens = [
        ScreenRect {
            id: "primary",
            left: 0,
            top: 0,
            right: 1440,
            bottom: 900,
        },
        ScreenRect {
            id: "right-secondary",
            left: 1440,
            top: 0,
            right: 4000,
            bottom: 1440,
        },
        ScreenRect {
            id: "above-secondary",
            left: 0,
            top: -1080,
            right: 1920,
            bottom: 0,
        },
    ];

    assert_eq!(
        resolve_scaled_cursor_monitor(Some((1600.0 * 2.0, 400.0 * 2.0)), Some(2.0), |x, y| {
            find_screen(&screens, x, y)
        }),
        Some("right-secondary")
    );

    assert_eq!(
        resolve_scaled_cursor_monitor(Some((500.0 * 2.0, -300.0 * 2.0)), Some(2.0), |x, y| {
            find_screen(&screens, x, y)
        }),
        Some("above-secondary")
    );

    for bad_scale in [
        None,
        Some(0.0),
        Some(-2.0),
        Some(f64::NAN),
        Some(f64::INFINITY),
    ] {
        assert_eq!(
            resolve_scaled_cursor_monitor(Some((1500.0, 200.0)), bad_scale, |x, y| {
                find_screen(&screens, x, y)
            }),
            Some("right-secondary"),
            "bad scale {bad_scale:?}"
        );
    }

    assert_eq!(
        resolve_scaled_cursor_monitor(None, Some(2.0), |x, y| find_screen(&screens, x, y)),
        None
    );
    assert_eq!(
        resolve_scaled_cursor_monitor(Some((f64::NAN, 100.0)), Some(2.0), |x, y| {
            find_screen(&screens, x, y)
        }),
        None
    );
}

#[test]
fn foreground_or_cursor_monitor_prefers_foreground_window_and_falls_back_to_pointer() {
    let screens = [
        ScreenRect {
            id: "primary",
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        },
        ScreenRect {
            id: "left-secondary",
            left: -2560,
            top: 0,
            right: 0,
            bottom: 1440,
        },
    ];

    let fg_center = rect_center(-1800, 100, -400, 900);
    assert_eq!(fg_center, Some((-1100.0, 500.0)));
    assert_eq!(
        resolve_foreground_or_cursor_monitor(fg_center, Some((500.0, 500.0)), |x, y| {
            find_screen(&screens, x, y)
        }),
        Some("left-secondary")
    );

    assert_eq!(
        resolve_foreground_or_cursor_monitor(
            Some((9000.0, 9000.0)),
            Some((-800.0, 300.0)),
            |x, y| find_screen(&screens, x, y)
        ),
        Some("left-secondary")
    );

    assert_eq!(rect_center(100, 100, 100, 200), None);
    assert_eq!(rect_center(200, 100, 100, 200), None);
    assert_eq!(rect_center(100, 300, 200, 200), None);
    assert_eq!(
        resolve_foreground_or_cursor_monitor(None, Some((400.0, 400.0)), |x, y| {
            find_screen(&screens, x, y)
        }),
        Some("primary")
    );

    assert_eq!(
        rect_center(i32::MIN, 0, i32::MIN + 100, 100),
        Some((f64::from(i32::MIN) + 50.0, 50.0))
    );
}

#[test]
fn wayland_env_detection_handles_display_and_session_type() {
    assert!(is_wayland_env(Some(OsStr::new("wayland-0")), None));
    assert!(is_wayland_env(None, Some("wayland")));
    assert!(is_wayland_env(None, Some("Wayland")));
    assert!(!is_wayland_env(Some(OsStr::new("")), Some("x11")));
    assert!(!is_wayland_env(None, Some("x11")));
    assert!(!is_wayland_env(None, None));
}

#[test]
fn macos_top_safe_inset_matches_notched_primary_and_external_displays() {
    let screens = [
        MacosScreenGeometry {
            cocoa_x: 0.0,
            cocoa_y: 0.0,
            width: 1512.0,
            height: 982.0,
            safe_area_top: 32.0,
        },
        MacosScreenGeometry {
            cocoa_x: 1512.0,
            cocoa_y: 982.0 - 1440.0,
            width: 2560.0,
            height: 1440.0,
            safe_area_top: 0.0,
        },
        MacosScreenGeometry {
            cocoa_x: 0.0,
            cocoa_y: 982.0,
            width: 1920.0,
            height: 1080.0,
            safe_area_top: 0.0,
        },
    ];
    let main_height = 982.0;

    assert_eq!(
        match_macos_top_safe_inset(0.0, 0.0, 1512.0, 982.0, main_height, &screens),
        32.0
    );
    assert_eq!(
        match_macos_top_safe_inset(1512.0, 0.0, 2560.0, 1440.0, main_height, &screens),
        0.0
    );
    assert_eq!(
        match_macos_top_safe_inset(0.0, -1080.0, 1920.0, 1080.0, main_height, &screens),
        0.0
    );
    assert_eq!(
        match_macos_top_safe_inset(4000.0, 0.0, 1280.0, 720.0, main_height, &screens),
        0.0
    );
    assert_eq!(
        match_macos_top_safe_inset(0.0, 0.0, 1512.0, 982.0, 0.0, &screens),
        0.0
    );
}
