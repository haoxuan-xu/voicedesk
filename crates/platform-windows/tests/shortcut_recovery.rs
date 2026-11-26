mod support;

use std::sync::{Arc, Mutex};

use dictation_types::{HotkeyTriggerMode, KeyCode, ModifierKey, ShortcutState};
use platform_windows::keys::{self, VirtualKey, scan, vk};
use platform_windows::{
    HealthAction, HookAction, HookHealth, HotkeyTuning, KeyState, MouseButton, ProbeKind,
    ShortcutMatcher,
};
use support::*;

#[derive(Clone, Default)]
struct Hardware(Arc<Mutex<(Vec<VirtualKey>, Vec<MouseButton>)>>);

impl KeyState for Hardware {
    fn key_down(&self, key: VirtualKey) -> bool {
        self.0.lock().unwrap().0.contains(&key)
    }

    fn button_down(&self, button: MouseButton) -> bool {
        self.0.lock().unwrap().1.contains(&button)
    }
}

fn with_hardware(bindings: Vec<dictation_types::HotkeyBinding>) -> (Keys, Hardware) {
    let hardware = Hardware::default();
    let mut matcher = ShortcutMatcher::with_key_state(Box::new(hardware.clone()));
    for binding in bindings {
        matcher.register(binding).unwrap();
    }
    (Keys { matcher, now: 1000 }, hardware)
}

#[test]
fn missed_key_or_modifier_release_recovers_via_key_state() {
    let (mut keys, hardware) = with_hardware(vec![lone("talk", ModifierKey::RightAlt)]);
    hardware.0.lock().unwrap().0.push(KEY_A);
    keys.key_down(KEY_A);
    assert!(keys.key_down(vk::RIGHT_ALT).0.is_empty());
    keys.key_up(vk::RIGHT_ALT);

    hardware.0.lock().unwrap().0.clear();
    let (events, _) = keys.key_down(vk::RIGHT_ALT);
    assert_eq!(states(&events), one("talk", ShortcutState::Pressed));
    keys.key_up(vk::RIGHT_ALT);

    hardware.0.lock().unwrap().0.push(vk::LEFT_SHIFT);
    keys.key_down(vk::LEFT_SHIFT);
    assert!(keys.key_down(vk::RIGHT_ALT).0.is_empty());
    keys.key_up(vk::RIGHT_ALT);

    hardware.0.lock().unwrap().0.clear();
    let (events, _) = keys.key_down(vk::RIGHT_ALT);
    assert_eq!(states(&events), one("talk", ShortcutState::Pressed));
    keys.key_up(vk::RIGHT_ALT);
}

#[test]
fn active_lone_modifier_repeat_after_synthetic_release_does_not_interrupt() {
    let (mut keys, hardware) = with_hardware(vec![lone("talk", ModifierKey::RightAlt)]);
    hardware.0.lock().unwrap().0.push(vk::RIGHT_ALT);
    let (events, action) = keys.key_down(vk::RIGHT_ALT);
    assert_eq!(states(&events), one("talk", ShortcutState::Pressed));
    assert_eq!(action, HookAction::pass_through());

    hardware.0.lock().unwrap().0.clear();
    for _ in 0..3 {
        assert_eq!(
            keys.key_down(vk::RIGHT_ALT),
            (vec![], HookAction::pass_through())
        );
    }

    let (events, action) = keys.key_up(vk::RIGHT_ALT);
    assert_eq!(states(&events), one("talk", ShortcutState::Released));
    assert_eq!(action, HookAction::pass_through_with_menu_mask());
}

#[test]
fn active_modifier_chord_repeat_after_synthetic_release_does_not_interrupt() {
    let (mut keys, hardware) = with_hardware(vec![chord(
        "talk",
        &[ModifierKey::LeftControl, ModifierKey::LeftMeta],
    )]);
    hardware.0.lock().unwrap().0.push(vk::LEFT_CONTROL);
    keys.key_down(vk::LEFT_CONTROL);
    hardware.0.lock().unwrap().0.push(vk::LEFT_WIN);
    assert_eq!(
        states(&keys.key_down(vk::LEFT_WIN).0),
        one("talk", ShortcutState::Pressed)
    );

    hardware.0.lock().unwrap().0.clear();
    assert_eq!(
        keys.key_down(vk::LEFT_WIN),
        (vec![], HookAction::pass_through())
    );
    assert_eq!(
        keys.key_down(vk::LEFT_CONTROL),
        (vec![], HookAction::pass_through())
    );
    assert_eq!(
        keys.key_down(vk::LEFT_WIN),
        (vec![], HookAction::pass_through())
    );

    assert_eq!(
        states(&keys.key_up(vk::LEFT_CONTROL).0),
        one("talk", ShortcutState::Released)
    );
    assert_eq!(
        keys.key_up(vk::LEFT_WIN),
        (vec![], HookAction::pass_through())
    );
}

#[test]
fn active_combination_modifier_repeat_after_synthetic_release_does_not_interrupt() {
    let (mut keys, hardware) = with_hardware(vec![combo(
        "talk",
        &[ModifierKey::LeftControl],
        KeyCode::Space,
    )]);
    hardware.0.lock().unwrap().0.push(vk::LEFT_CONTROL);
    keys.key_down(vk::LEFT_CONTROL);
    let (events, action) = keys.key_down(SPACE);
    assert_eq!(states(&events), one("talk", ShortcutState::Pressed));
    assert_eq!(action, HookAction::swallow());

    hardware.0.lock().unwrap().0.clear();
    assert_eq!(
        keys.key_down(vk::LEFT_CONTROL),
        (vec![], HookAction::pass_through())
    );
    assert_eq!(keys.key_down(SPACE), (vec![], HookAction::swallow()));

    let (events, action) = keys.key_up(SPACE);
    assert_eq!(states(&events), one("talk", ShortcutState::Released));
    assert_eq!(action, HookAction::swallow());
}

#[test]
fn missed_active_modifier_release_finishes_on_next_tap_without_sticking() {
    let set_right_alt = |hardware: &Hardware, down: bool| {
        let mut keys = hardware.0.lock().unwrap();
        keys.0.clear();
        if down {
            keys.0.push(vk::RIGHT_ALT);
        }
    };

    let (mut keys, hardware) = with_hardware(vec![lone("talk", ModifierKey::RightAlt)]);
    set_right_alt(&hardware, true);
    assert_eq!(
        states(&keys.key_down(vk::RIGHT_ALT).0),
        one("talk", ShortcutState::Pressed)
    );
    set_right_alt(&hardware, false);

    assert_eq!(
        keys.key_down(vk::RIGHT_ALT),
        (vec![], HookAction::pass_through())
    );
    assert_eq!(
        states(&keys.key_up(vk::RIGHT_ALT).0),
        one("talk", ShortcutState::Released)
    );

    set_right_alt(&hardware, true);
    assert_eq!(
        states(&keys.key_down(vk::RIGHT_ALT).0),
        one("talk", ShortcutState::Pressed)
    );
    set_right_alt(&hardware, false);
    assert_eq!(
        states(&keys.key_up(vk::RIGHT_ALT).0),
        one("talk", ShortcutState::Released)
    );

    let (mut keys, hardware) = with_hardware(vec![lone_toggle("talk", ModifierKey::RightAlt)]);
    let tap = vec![
        ("talk".to_owned(), ShortcutState::Pressed),
        ("talk".to_owned(), ShortcutState::Released),
    ];
    set_right_alt(&hardware, true);
    assert!(keys.key_down(vk::RIGHT_ALT).0.is_empty());
    set_right_alt(&hardware, false);

    assert!(keys.key_down(vk::RIGHT_ALT).0.is_empty());
    assert_eq!(states(&keys.key_up(vk::RIGHT_ALT).0), tap);

    set_right_alt(&hardware, true);
    assert!(keys.key_down(vk::RIGHT_ALT).0.is_empty());
    set_right_alt(&hardware, false);
    assert_eq!(states(&keys.key_up(vk::RIGHT_ALT).0), tap);
}

#[test]
fn held_main_mouse_button_reported_by_hardware_blocks_lone_modifier() {
    let (mut keys, hardware) = with_hardware(vec![lone("talk", ModifierKey::RightAlt)]);
    hardware.0.lock().unwrap().1.push(MouseButton::Left);
    assert!(keys.key_down(vk::RIGHT_ALT).0.is_empty());
    keys.key_up(vk::RIGHT_ALT);

    hardware.0.lock().unwrap().1.clear();
    assert_eq!(
        states(&keys.key_down(vk::RIGHT_ALT).0),
        one("talk", ShortcutState::Pressed)
    );
}

#[test]
fn swallowed_key_is_not_dropped_even_when_key_state_reports_up() {
    let (mut keys, hardware) = with_hardware(vec![
        combo("combo", &[ModifierKey::LeftControl], KeyCode::Space),
        lone("lone", ModifierKey::RightAlt),
    ]);
    hardware.0.lock().unwrap().0.push(vk::LEFT_CONTROL);
    keys.key_down(vk::LEFT_CONTROL);
    assert_eq!(keys.key_down(SPACE).1, HookAction::swallow());
    hardware.0.lock().unwrap().0.clear();
    keys.key_up(vk::LEFT_CONTROL);

    assert!(keys.key_down(vk::RIGHT_ALT).0.is_empty());
    keys.key_up(vk::RIGHT_ALT);
    assert_eq!(keys.key_up(SPACE), (vec![], HookAction::swallow()));
}

#[test]
fn interrupt_ends_active_press_once_and_preserves_swallowed_releases() {
    let mut keys = Keys::with(vec![
        combo("combo", &[ModifierKey::LeftControl], KeyCode::Space),
        lone("mouse", ModifierKey::MouseSideForward),
    ]);
    keys.key_down(vk::LEFT_CONTROL);
    keys.key_down(SPACE);
    let event = keys.matcher.interrupt(5000).expect("press in progress");
    assert_eq!(event.state, ShortcutState::Interrupted);
    assert_eq!(event.timestamp_ms, 5000);
    assert!(keys.matcher.interrupt(6000).is_none());

    assert_eq!(keys.key_down(SPACE), (vec![], HookAction::swallow()));
    assert_eq!(keys.key_up(SPACE), (vec![], HookAction::swallow()));
    assert_eq!(keys.key_down(SPACE), (vec![], HookAction::pass_through()));
    keys.key_up(SPACE);

    keys.mouse_down(MouseButton::SideForward);
    keys.matcher.interrupt(7000);
    assert_eq!(
        keys.mouse_up(MouseButton::SideForward),
        (vec![], HookAction::swallow())
    );
}

#[test]
fn after_interrupt_next_press_of_modifier_or_caps_lock_is_not_lost() {
    let mut keys = Keys::with(vec![
        lone("talk", ModifierKey::RightAlt),
        lone_toggle("caps", ModifierKey::CapsLock),
    ]);
    keys.key_down(vk::RIGHT_ALT);
    keys.matcher.interrupt(2000);
    assert_eq!(
        states(&keys.key_down(vk::RIGHT_ALT).0),
        one("talk", ShortcutState::Pressed)
    );
    assert_eq!(
        states(&keys.key_up(vk::RIGHT_ALT).0),
        one("talk", ShortcutState::Released)
    );

    keys.key_down(vk::CAPS_LOCK);
    keys.matcher.interrupt(3000);
    assert_eq!(
        states(&keys.key_down(vk::CAPS_LOCK).0),
        vec![
            ("caps".to_owned(), ShortcutState::Pressed),
            ("caps".to_owned(), ShortcutState::Released),
        ]
    );
}

#[test]
fn replacing_same_keys_keeps_press_while_changing_keys_interrupts() {
    let mut keys = Keys::with(vec![lone("talk", ModifierKey::RightAlt)]);
    keys.key_down(vk::RIGHT_ALT);
    keys.matcher
        .register(lone_toggle("talk", ModifierKey::RightAlt))
        .unwrap();
    assert!(keys.matcher.take_pending().is_empty());
    assert_eq!(
        states(&keys.key_up(vk::RIGHT_ALT).0),
        one("talk", ShortcutState::Released)
    );
    assert_eq!(
        keys.matcher.bindings()[0].trigger_mode,
        HotkeyTriggerMode::ToggleOnPress
    );

    assert!(keys.key_down(vk::RIGHT_ALT).0.is_empty());
    keys.matcher
        .register(lone("talk", ModifierKey::LeftControl))
        .unwrap();
    assert!(keys.matcher.take_pending().is_empty());
    assert!(keys.key_up(vk::RIGHT_ALT).0.is_empty());

    assert_eq!(
        states(&keys.key_down(vk::LEFT_CONTROL).0),
        one("talk", ShortcutState::Pressed)
    );
    keys.matcher
        .register(lone("talk", ModifierKey::RightAlt))
        .unwrap();
    assert_eq!(
        states(&keys.matcher.take_pending()),
        one("talk", ShortcutState::Interrupted)
    );
}

#[test]
fn normalize_virtual_key_resolves_neutral_modifiers_and_filters_altgr_and_masks() {
    assert_eq!(
        keys::normalize_virtual_key(u32::from(vk::SHIFT), 0x2A, false),
        Some(vk::LEFT_SHIFT)
    );
    assert_eq!(
        keys::normalize_virtual_key(u32::from(vk::SHIFT), scan::RIGHT_SHIFT, false),
        Some(vk::RIGHT_SHIFT)
    );
    assert_eq!(
        keys::normalize_virtual_key(u32::from(vk::CONTROL), 0x1D, false),
        Some(vk::LEFT_CONTROL)
    );
    assert_eq!(
        keys::normalize_virtual_key(u32::from(vk::CONTROL), 0x1D, true),
        Some(vk::RIGHT_CONTROL)
    );
    assert_eq!(
        keys::normalize_virtual_key(u32::from(vk::MENU), 0x38, false),
        Some(vk::LEFT_ALT)
    );
    assert_eq!(
        keys::normalize_virtual_key(u32::from(vk::MENU), 0x38, true),
        Some(vk::RIGHT_ALT)
    );

    assert_eq!(
        keys::normalize_virtual_key(
            u32::from(vk::LEFT_CONTROL),
            scan::ALTGR_FAKE_LEFT_CONTROL,
            false
        ),
        None
    );
    assert_eq!(
        keys::normalize_virtual_key(u32::from(vk::CONTROL), scan::ALTGR_FAKE_LEFT_CONTROL, false),
        None
    );
    assert_eq!(
        keys::normalize_virtual_key(u32::from(vk::RIGHT_ALT), 0x38, true),
        Some(vk::RIGHT_ALT)
    );

    assert_eq!(keys::normalize_virtual_key(0, 0, false), None);
    assert_eq!(
        keys::normalize_virtual_key(u32::from(vk::UNASSIGNED_MASK), 0, false),
        None
    );
    assert_eq!(keys::normalize_virtual_key(0x1_0000, 0, false), None);
}

#[test]
fn hook_health_never_probes_while_idle_or_when_foreground_is_inaccessible() {
    let tuning = HotkeyTuning {
        hook_health_check_interval_ms: 2000,
        hook_silent_before_probe_ms: 5000,
        hook_probe_timeout_ms: 1000,
        hook_missed_probes_before_stopped: 2,
    };
    let mut health = HookHealth::new(tuning, 0);

    assert_eq!(health.poll(2000, Some(100), true, 0, 0), HealthAction::None);
    assert_eq!(
        health.poll(30_000, Some(100), true, 0, 0),
        HealthAction::None
    );

    assert_eq!(
        health.poll(32_000, Some(200), false, 0, 0),
        HealthAction::None
    );
}

#[test]
fn hook_health_probes_silent_hook_recovers_on_echo_and_reports_removal_after_misses() {
    let tuning = HotkeyTuning {
        hook_health_check_interval_ms: 2000,
        hook_silent_before_probe_ms: 5000,
        hook_probe_timeout_ms: 1000,
        hook_missed_probes_before_stopped: 2,
    };
    let mut health = HookHealth::new(tuning, 0);
    assert_eq!(health.poll(1000, Some(10), true, 1, 1), HealthAction::None);

    assert_eq!(
        health.poll(7000, Some(20), true, 1, 50),
        HealthAction::SendProbe(ProbeKind::Keyboard)
    );
    health.record_probe_sent(ProbeKind::Keyboard, 7000, 1, 2, Some(25));
    assert_eq!(
        health.poll(15_000, Some(25), true, 2, 50),
        HealthAction::None
    );

    assert_eq!(
        health.poll(20_000, Some(30), true, 2, 80),
        HealthAction::SendProbe(ProbeKind::Keyboard)
    );
    health.record_probe_sent(ProbeKind::Keyboard, 20_000, 2, 2, Some(31));

    assert_eq!(
        health.poll(20_500, Some(31), true, 2, 85),
        HealthAction::None
    );

    assert_eq!(
        health.poll(21_500, Some(31), true, 2, 90),
        HealthAction::SendProbe(ProbeKind::Keyboard)
    );
    health.record_probe_sent(ProbeKind::Keyboard, 21_500, 2, 2, Some(32));

    assert_eq!(
        health.poll(23_000, Some(33), false, 2, 90),
        HealthAction::None
    );

    assert_eq!(
        health.poll(24_000, Some(34), true, 2, 95),
        HealthAction::SendProbe(ProbeKind::Keyboard)
    );
    health.record_probe_sent(ProbeKind::Keyboard, 24_000, 2, 2, Some(35));
    assert_eq!(
        health.poll(25_500, Some(35), true, 2, 100),
        HealthAction::HookRemoved
    );
}

#[test]
fn hook_health_detects_mouse_hook_removal_when_keyboard_stays_active() {
    let tuning = HotkeyTuning {
        hook_health_check_interval_ms: 1000,
        hook_silent_before_probe_ms: 4000,
        hook_probe_timeout_ms: 500,
        hook_missed_probes_before_stopped: 1,
    };
    let mut health = HookHealth::new(tuning, 0);
    assert_eq!(health.poll(1000, Some(10), true, 5, 1), HealthAction::None);
    assert_eq!(
        health.poll(6000, Some(20), true, 25, 1),
        HealthAction::SendProbe(ProbeKind::Mouse)
    );
    health.record_probe_sent(ProbeKind::Mouse, 6000, 1, 1, Some(21));
    assert_eq!(
        health.poll(6600, Some(21), true, 30, 1),
        HealthAction::HookRemoved
    );
}
