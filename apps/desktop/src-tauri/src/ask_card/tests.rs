use tauri::{PhysicalPosition, PhysicalRect, PhysicalSize};

use super::*;
use dictation_types::AppError;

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
fn clamp_height_enforces_configured_bounds_and_handles_non_finite() {
    let config = crate::app_config().ask_card;
    assert_eq!(clamp_height(f64::NAN, &config), config.min_height);
    assert_eq!(clamp_height(f64::INFINITY, &config), config.min_height);
    assert_eq!(clamp_height(10.0, &config), config.min_height);
    assert_eq!(clamp_height(240.0, &config), 240.0);
    assert_eq!(clamp_height(999.0, &config), config.max_height);
}

#[test]
fn position_anchors_bottom_edge_as_card_grows_upward_on_primary_and_secondary_monitors() {
    let config = crate::app_config().ask_card;
    let primary = work_area(0, 0, 2880, 1800, 2.0);
    let short = position_in_work_area(primary, config.width, 140.0, config.bottom_offset);
    let tall = position_in_work_area(primary, config.width, 320.0, config.bottom_offset);

    assert_eq!(short.x, tall.x);
    assert_eq!(short.x, (1440.0 - config.width) / 2.0);
    assert_eq!(short.y + 140.0, tall.y + 320.0);
    assert_eq!(tall.y + 320.0, 900.0 - config.bottom_offset);

    let secondary = work_area(1920, 0, 2560, 1400, 1.0);
    let sec_pos = position_in_work_area(secondary, config.width, 200.0, config.bottom_offset);
    assert_eq!(sec_pos.x, 1920.0 + (2560.0 - config.width) / 2.0);
    assert_eq!(sec_pos.y, 1400.0 - 200.0 - config.bottom_offset);

    let win_secondary = work_area(2880, 0, 1920, 1040, 1.5);
    let phys_short =
        physical_position_in_work_area(win_secondary, config.width, 140.0, config.bottom_offset);
    let phys_tall =
        physical_position_in_work_area(win_secondary, config.width, 320.0, config.bottom_offset);
    assert_eq!(phys_short.x, phys_tall.x);
    assert_eq!(
        phys_short.x,
        2880 + (1920 - (config.width * 1.5) as i32) / 2
    );
    assert_eq!(
        phys_short.y + (140.0 * 1.5) as i32,
        phys_tall.y + (320.0 * 1.5) as i32
    );
}

#[cfg(target_os = "macos")]
#[test]
fn cocoa_frame_converts_top_left_logical_coordinates_across_monitors() {
    let main_height = 900.0;

    let primary = super::macos::cocoa_frame_from_top_left(main_height, 500.0, 676.0, 440.0, 200.0);
    assert_eq!(primary.origin.x, 500.0);
    assert_eq!(primary.origin.y, 24.0);
    assert_eq!(primary.size.width, 440.0);
    assert_eq!(primary.size.height, 200.0);

    let above = super::macos::cocoa_frame_from_top_left(main_height, 300.0, -224.0, 440.0, 200.0);
    assert_eq!(above.origin.x, 300.0);
    assert_eq!(above.origin.y, 924.0);

    let right = super::macos::cocoa_frame_from_top_left(main_height, 2000.0, 1216.0, 440.0, 200.0);
    assert_eq!(right.origin.x, 2000.0);
    assert_eq!(right.origin.y, -516.0);
}

#[test]
fn card_state_transitions_cover_thinking_streaming_done_error_and_anchor_reset() {
    let mut state = CardState::new();
    assert_eq!(state.view, AskCardView::Hidden);
    assert!(!state.view.is_generating());

    state.anchor = Some(work_area(1920, 0, 1920, 1080, 1.0));
    let thinking = state.apply_thinking("What is Rust?".to_owned());
    assert!(thinking.is_generating());
    assert_eq!(
        thinking,
        AskCardView::Thinking {
            question: "What is Rust?".to_owned()
        }
    );

    let first = state.apply_delta("A systems ").expect("delta applied");
    assert!(first.is_generating());
    assert_eq!(
        first,
        AskCardView::Streaming {
            question: "What is Rust?".to_owned(),
            answer: "A systems ".to_owned(),
        }
    );

    let second = state.apply_delta("language.").expect("delta appended");
    assert_eq!(
        second,
        AskCardView::Streaming {
            question: "What is Rust?".to_owned(),
            answer: "A systems language.".to_owned(),
        }
    );

    let (hidden, was_generating, _) = state.apply_hidden();
    assert_eq!(hidden, AskCardView::Hidden);
    assert!(was_generating);
    assert!(state.anchor.is_none());
    assert!(state.apply_delta("ignored after hide").is_none());

    let done = state.apply_done("Q".to_owned(), "A".to_owned(), true);
    assert!(!done.is_generating());
    let (_, was_generating_after_done, _) = state.apply_hidden();
    assert!(!was_generating_after_done);

    let err = state.apply_error(
        "Q".to_owned(),
        Problem::from(&AppError::secret_missing("missing key")),
        true,
    );
    assert!(!err.is_generating());
    assert!(matches!(
        err,
        AskCardView::Error {
            can_open_settings: true,
            ..
        }
    ));
}

#[test]
fn user_drag_keeps_position_through_resizes_and_discards_stale_session_updates() {
    let config = crate::app_config().ask_card;
    let monitor = work_area(0, 0, 2880, 1800, 2.0);
    let mut state = CardState::new();

    assert!(state.active_session_id().is_none());
    assert!(state.begin_drag(0).is_none());
    assert!(!state.user_positioned);

    state.apply_thinking("Explain ownership".to_owned());
    let session_1 = state.prepare_show(&config, true);
    assert_eq!(state.height, config.min_height);
    assert!(!state.user_positioned);
    assert!(state.anchor.is_none());
    state.set_anchor_for_session(session_1, Some(monitor));

    assert_eq!(
        state.prepare_resize(220.0, &config),
        ResizeAction::ApplyGeometry {
            session_id: session_1
        }
    );
    let geom = state
        .geometry_for_session(session_1)
        .expect("session 1 active");
    assert_eq!(geom.height, 220.0);
    assert!(!geom.user_positioned);
    let anchor = geom.anchor.expect("anchored monitor preserved");
    assert_eq!(anchor.area.size.width, monitor.area.size.width);
    assert_eq!(anchor.scale, monitor.scale);

    assert_eq!(state.begin_drag(session_1), Some(false));
    assert!(state.user_positioned);
    state.rollback_drag(session_1, false);
    assert!(!state.user_positioned);

    assert_eq!(state.begin_drag(session_1), Some(false));
    assert!(state.user_positioned);
    assert_eq!(state.begin_drag(session_1), Some(true));
    state.rollback_drag(session_1, true);
    assert!(state.user_positioned);

    state.apply_delta("Ownership governs memory.");
    assert_eq!(
        state.prepare_resize(300.0, &config),
        ResizeAction::ApplyGeometry {
            session_id: session_1
        }
    );
    let dragged_geom = state
        .geometry_for_session(session_1)
        .expect("session 1 still active");
    assert_eq!(dragged_geom.height, 300.0);
    assert!(dragged_geom.user_positioned);

    state.apply_done(
        "Explain ownership".to_owned(),
        "Ownership governs memory.".to_owned(),
        false,
    );
    let done_session = state.prepare_show(&config, false);
    assert_eq!(done_session, session_1);
    assert!(state.user_positioned);
    assert_eq!(state.height, 300.0);

    assert_eq!(
        state.prepare_resize(300.0, &config),
        ResizeAction::RefreshShadow {
            session_id: session_1
        }
    );
    assert_eq!(state.prepare_resize(300.0, &config), ResizeAction::None);

    state.apply_thinking("Next question".to_owned());
    let session_2 = state.prepare_show(&config, true);
    assert_ne!(session_2, session_1);
    assert!(!state.user_positioned);
    assert!(state.anchor.is_none());
    assert_eq!(state.height, config.min_height);
    assert!(state.geometry_for_session(session_1).is_none());
    assert!(state.begin_drag(session_1).is_none());
    state.set_anchor_for_session(session_1, Some(monitor));
    assert!(state.anchor.is_none());

    assert_eq!(state.begin_drag(session_2), Some(false));
    state.set_anchor_for_session(session_2, Some(monitor));
    let (_, _, hide_session) = state.apply_hidden();
    assert!(state.is_hidden_session(hide_session));
    assert!(!state.user_positioned);
    assert!(state.anchor.is_none());
    assert!(state.geometry_for_session(session_2).is_none());
    assert_eq!(state.prepare_resize(180.0, &config), ResizeAction::None);

    state.apply_thinking("Reopened".to_owned());
    let session_3 = state.prepare_show(&config, true);
    assert_ne!(session_3, hide_session);
    assert!(!state.is_hidden_session(hide_session));
}

#[test]
fn clamped_top_left_y_keeps_downward_growth_within_screen_work_area() {
    assert_eq!(clamped_top_left_y(200.0, 320.0, 0.0, 900.0), None);

    assert_eq!(clamped_top_left_y(756.0, 360.0, 0.0, 900.0), Some(540.0));

    assert_eq!(
        clamped_top_left_y(2000.0, 360.0, 1080.0, 1080.0),
        Some(1800.0)
    );

    assert_eq!(clamped_top_left_y(100.0, 360.0, 40.0, 300.0), Some(40.0));
    assert_eq!(clamped_top_left_y(40.0, 360.0, 40.0, 300.0), None);
}

#[cfg(target_os = "macos")]
#[test]
fn cocoa_frame_preserving_top_left_grows_downward_and_clamps_to_visible_bottom() {
    use objc2_foundation::{NSPoint, NSRect, NSSize};

    let primary_visible = Some(NSRect::new(
        NSPoint::new(0.0, 24.0),
        NSSize::new(1440.0, 852.0),
    ));
    let dragged = NSRect::new(NSPoint::new(900.0, 560.0), NSSize::new(440.0, 140.0));
    let grown =
        super::macos::cocoa_frame_preserving_top_left(dragged, 440.0, 320.0, primary_visible);
    assert_eq!(grown.origin.x, 900.0);
    assert_eq!(grown.origin.y, 380.0);
    assert_eq!(grown.size.width, 440.0);
    assert_eq!(grown.size.height, 320.0);
    assert_eq!(
        grown.origin.y + grown.size.height,
        dragged.origin.y + dragged.size.height
    );

    let shrunk =
        super::macos::cocoa_frame_preserving_top_left(grown, 440.0, 120.0, primary_visible);
    assert_eq!(shrunk.origin.x, 900.0);
    assert_eq!(shrunk.origin.y, 580.0);
    assert_eq!(
        shrunk.origin.y + shrunk.size.height,
        dragged.origin.y + dragged.size.height
    );

    let near_bottom = NSRect::new(NSPoint::new(400.0, 24.0), NSSize::new(440.0, 120.0));
    let clamped =
        super::macos::cocoa_frame_preserving_top_left(near_bottom, 440.0, 360.0, primary_visible);
    assert_eq!(clamped.origin.x, 400.0);
    assert_eq!(clamped.origin.y, 24.0);
    assert_eq!(clamped.size.height, 360.0);

    let lower_visible = Some(NSRect::new(
        NSPoint::new(0.0, -1080.0),
        NSSize::new(1920.0, 1080.0),
    ));
    let lower_display = NSRect::new(NSPoint::new(120.0, -300.0), NSSize::new(440.0, 160.0));
    let expanded =
        super::macos::cocoa_frame_preserving_top_left(lower_display, 440.0, 280.0, lower_visible);
    assert_eq!(expanded.origin.x, 120.0);
    assert_eq!(expanded.origin.y, -420.0);

    let lower_bottom = NSRect::new(NSPoint::new(120.0, -1056.0), NSSize::new(440.0, 120.0));
    let lower_clamped =
        super::macos::cocoa_frame_preserving_top_left(lower_bottom, 440.0, 360.0, lower_visible);
    assert_eq!(lower_clamped.origin.y, -1080.0);

    let short_visible = Some(NSRect::new(
        NSPoint::new(0.0, 0.0),
        NSSize::new(800.0, 300.0),
    ));
    let short_card = NSRect::new(NSPoint::new(100.0, 100.0), NSSize::new(440.0, 120.0));
    let short_clamped =
        super::macos::cocoa_frame_preserving_top_left(short_card, 440.0, 360.0, short_visible);
    assert_eq!(short_clamped.origin.y + short_clamped.size.height, 300.0);
}

#[cfg(target_os = "macos")]
#[test]
fn drag_event_selection_requires_matching_panel_left_mouse_down() {
    use super::macos::{DragEventCandidate, DragEventSource, select_drag_event_source};

    let panel_num = 42;
    let other_num = 99;
    let panel_down = Some(DragEventCandidate {
        is_left_mouse_down: true,
        window_number: panel_num,
    });
    let panel_dragged = Some(DragEventCandidate {
        is_left_mouse_down: false,
        window_number: panel_num,
    });
    let other_down = Some(DragEventCandidate {
        is_left_mouse_down: true,
        window_number: other_num,
    });

    assert_eq!(
        select_drag_event_source(panel_down, None, panel_num, true),
        Some(DragEventSource::Current)
    );
    assert_eq!(
        select_drag_event_source(panel_down, None, panel_num, false),
        None
    );
    assert_eq!(
        select_drag_event_source(panel_dragged, panel_down, panel_num, true),
        Some(DragEventSource::Cached)
    );
    assert_eq!(
        select_drag_event_source(panel_dragged, panel_down, panel_num, false),
        None
    );
    assert_eq!(
        select_drag_event_source(other_down, other_down, panel_num, true),
        None
    );
    assert_eq!(
        select_drag_event_source(panel_dragged, None, panel_num, true),
        None
    );
}
