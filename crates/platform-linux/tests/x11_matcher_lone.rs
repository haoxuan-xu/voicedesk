mod support;

use dictation_types::{HotkeyBinding, HotkeyTriggerMode, KeyCode, ModifierKey, ShortcutState};
use platform_linux::x11::Disposition;
use platform_linux::x11::keys::{button, kc};
use support::*;

fn right_alt() -> Keys {
    Keys::with(vec![lone("talk", ModifierKey::RightAlt)])
}

#[test]
fn lone_modifiers_press_and_release_per_side_and_never_swallow() {
    let pairs = [
        (ModifierKey::LeftShift, kc::LEFT_SHIFT, kc::RIGHT_SHIFT),
        (ModifierKey::RightShift, kc::RIGHT_SHIFT, kc::LEFT_SHIFT),
        (
            ModifierKey::LeftControl,
            kc::LEFT_CONTROL,
            kc::RIGHT_CONTROL,
        ),
        (
            ModifierKey::RightControl,
            kc::RIGHT_CONTROL,
            kc::LEFT_CONTROL,
        ),
        (ModifierKey::LeftAlt, kc::LEFT_ALT, kc::RIGHT_ALT),
        (ModifierKey::RightAlt, kc::RIGHT_ALT, kc::LEFT_ALT),
        (ModifierKey::LeftMeta, kc::LEFT_META, kc::RIGHT_META),
        (ModifierKey::RightMeta, kc::RIGHT_META, kc::LEFT_META),
    ];
    for (modifier, own_kc, other_kc) in pairs {
        let mut keys = Keys::with(vec![lone("talk", modifier)]);
        let (events, disposition) = keys.down(own_kc);
        assert_eq!(states(&events), one("talk", ShortcutState::Pressed));
        assert_eq!(events[0].timestamp_ms, keys.now);
        assert_eq!(
            disposition,
            Disposition::PassThrough,
            "lone modifiers are never swallowed on X11"
        );
        assert_eq!(keys.repeat(own_kc), (vec![], Disposition::PassThrough));

        let (events, disposition) = keys.up(own_kc);
        assert_eq!(states(&events), one("talk", ShortcutState::Released));
        assert_eq!(disposition, Disposition::PassThrough);

        assert_eq!(keys.down(other_kc), (vec![], Disposition::PassThrough));
        assert_eq!(keys.up(other_kc), (vec![], Disposition::PassThrough));
    }
}

#[test]
fn another_key_or_modifier_interrupts_a_lone_modifier_and_nothing_is_swallowed() {
    let mut keys = right_alt();
    keys.down(kc::RIGHT_ALT);
    let (events, disposition) = keys.down(KEY_E);
    assert_eq!(states(&events), one("talk", ShortcutState::Interrupted));
    assert_eq!(disposition, Disposition::PassThrough);
    assert_eq!(keys.up(KEY_E), (vec![], Disposition::PassThrough));
    assert_eq!(keys.up(kc::RIGHT_ALT), (vec![], Disposition::PassThrough));

    for joining in [kc::LEFT_SHIFT, kc::LEFT_ALT] {
        let mut keys = right_alt();
        keys.down(kc::RIGHT_ALT);
        let (events, disposition) = keys.down(joining);
        assert_eq!(states(&events), one("talk", ShortcutState::Interrupted));
        assert_eq!(disposition, Disposition::PassThrough);
    }
}

#[test]
fn lone_modifier_and_combination_on_it_both_work() {
    let mut keys = Keys::with(vec![
        lone("lone", ModifierKey::RightAlt),
        combo("combo", &[ModifierKey::RightAlt], KeyCode::Space),
    ]);
    let (events, disposition) = keys.down(kc::RIGHT_ALT);
    assert_eq!(states(&events), one("lone", ShortcutState::Pressed));
    assert_eq!(disposition, Disposition::PassThrough);

    let (events, disposition) = keys.down(SPACE);
    assert_eq!(
        states(&events),
        vec![
            ("lone".to_owned(), ShortcutState::Interrupted),
            ("combo".to_owned(), ShortcutState::Pressed),
        ]
    );
    assert_eq!(disposition, Disposition::Swallow);
}

#[test]
fn holding_lone_modifier_and_pressing_escape_interrupts_rather_than_double_firing_escape() {
    let mut keys = Keys::with(vec![
        lone("talk", ModifierKey::RightAlt),
        HotkeyBinding::combination(
            id("cancel-dictation"),
            vec![],
            KeyCode::Escape,
            HotkeyTriggerMode::ToggleOnPress,
        ),
    ]);
    keys.down(kc::RIGHT_ALT);
    let (events, disposition) = keys.down(kc::ESCAPE);
    assert_eq!(states(&events), one("talk", ShortcutState::Interrupted));
    assert_eq!(disposition, Disposition::PassThrough);
}

#[test]
fn lone_modifier_does_not_fire_while_another_key_or_button_is_held() {
    let mut keys = right_alt();
    keys.down(kc::LEFT_SHIFT);
    assert_eq!(keys.down(kc::RIGHT_ALT), (vec![], Disposition::PassThrough));
    keys.up(kc::RIGHT_ALT);
    keys.up(kc::LEFT_SHIFT);

    keys.down(KEY_A);
    assert_eq!(keys.down(kc::RIGHT_ALT), (vec![], Disposition::PassThrough));
    keys.up(kc::RIGHT_ALT);
    keys.up(KEY_A);

    keys.button_down(button::LEFT);
    assert_eq!(keys.down(kc::RIGHT_ALT), (vec![], Disposition::PassThrough));
    keys.up(kc::RIGHT_ALT);
    keys.button_up(button::LEFT);
}

#[test]
fn caps_lock_defers_until_clean_release_cancels_silently_and_never_swallows() {
    let mut keys = Keys::with(vec![lone_toggle("caps", ModifierKey::CapsLock)]);
    let (events, disposition) = keys.down(kc::CAPS_LOCK);
    let pressed_at = keys.now;
    assert!(events.is_empty());
    assert_eq!(disposition, Disposition::PassThrough);
    assert_eq!(
        keys.repeat(kc::CAPS_LOCK),
        (vec![], Disposition::PassThrough)
    );

    let (events, disposition) = keys.up(kc::CAPS_LOCK);
    let released_at = keys.now;
    assert_eq!(
        states(&events),
        vec![
            ("caps".to_owned(), ShortcutState::Pressed),
            ("caps".to_owned(), ShortcutState::Released),
        ]
    );
    assert_eq!(events[0].timestamp_ms, pressed_at);
    assert_eq!(events[1].timestamp_ms, released_at);
    assert_eq!(disposition, Disposition::PassThrough);

    assert!(keys.down(kc::CAPS_LOCK).0.is_empty());
    assert_eq!(keys.down(KEY_A), (vec![], Disposition::PassThrough));
    keys.up(KEY_A);
    assert_eq!(keys.up(kc::CAPS_LOCK), (vec![], Disposition::PassThrough));

    keys.down(kc::LEFT_SHIFT);
    assert_eq!(keys.down(kc::CAPS_LOCK), (vec![], Disposition::PassThrough));
    keys.up(kc::CAPS_LOCK);
    keys.up(kc::LEFT_SHIFT);
}

#[test]
fn caps_lock_double_tap_reports_consecutive_press_and_release_pairs() {
    let mut keys = Keys::with(vec![lone_double_tap("caps", ModifierKey::CapsLock)]);
    for _ in 0..2 {
        let (events, disposition) = keys.down(kc::CAPS_LOCK);
        let pressed_at = keys.now;
        assert!(events.is_empty());
        assert_eq!(disposition, Disposition::PassThrough);
        let (events, disposition) = keys.up(kc::CAPS_LOCK);
        let released_at = keys.now;
        assert_eq!(
            states(&events),
            vec![
                ("caps".to_owned(), ShortcutState::Pressed),
                ("caps".to_owned(), ShortcutState::Released),
            ]
        );
        assert_eq!(events[0].timestamp_ms, pressed_at);
        assert_eq!(events[1].timestamp_ms, released_at);
        assert_eq!(disposition, Disposition::PassThrough);
    }
}

#[test]
fn toggled_lock_keys_do_not_block_lone_modifiers_or_side_buttons() {
    let mut keys = Keys::with(vec![
        lone("alt", ModifierKey::RightAlt),
        lone("side", ModifierKey::MouseSideBack),
    ]);
    for lock_kc in [kc::CAPS_LOCK, kc::NUM_LOCK, kc::SCROLL_LOCK] {
        keys.down(lock_kc);
        keys.up(lock_kc);
    }
    let (events, _) = keys.down(kc::RIGHT_ALT);
    assert_eq!(states(&events), one("alt", ShortcutState::Pressed));
    keys.up(kc::RIGHT_ALT);

    let (events, disposition) = keys.button_down(button::SIDE_BACK);
    assert_eq!(states(&events), one("side", ShortcutState::Pressed));
    assert_eq!(disposition, Disposition::Swallow);
    keys.button_up(button::SIDE_BACK);
}

#[test]
fn mouse_side_buttons_press_release_swallow_and_interrupt() {
    for (modifier, btn, other_btn) in [
        (
            ModifierKey::MouseSideBack,
            button::SIDE_BACK,
            button::SIDE_FORWARD,
        ),
        (
            ModifierKey::MouseSideForward,
            button::SIDE_FORWARD,
            button::SIDE_BACK,
        ),
    ] {
        let mut keys = Keys::with(vec![lone("side", modifier)]);
        let (events, disposition) = keys.button_down(btn);
        assert_eq!(states(&events), one("side", ShortcutState::Pressed));
        assert_eq!(disposition, Disposition::Swallow);
        assert!(keys.matcher.should_swallow_grabbed_button(btn));

        let (events, disposition) = keys.button_up(btn);
        assert_eq!(states(&events), one("side", ShortcutState::Released));
        assert_eq!(disposition, Disposition::Swallow);

        assert_eq!(
            keys.button_down(other_btn),
            (vec![], Disposition::PassThrough)
        );
        assert_eq!(
            keys.button_up(other_btn),
            (vec![], Disposition::PassThrough)
        );
        assert_eq!(
            keys.button_down(button::LEFT),
            (vec![], Disposition::PassThrough)
        );
        assert_eq!(
            keys.button_up(button::LEFT),
            (vec![], Disposition::PassThrough)
        );

        keys.down(kc::LEFT_CONTROL);
        assert!(!keys.matcher.should_swallow_grabbed_button(btn));
        assert_eq!(keys.button_down(btn), (vec![], Disposition::PassThrough));
        assert!(!keys.matcher.should_swallow_grabbed_button(btn));
        keys.button_up(btn);
        keys.up(kc::LEFT_CONTROL);

        keys.button_down(btn);
        let (events, _) = keys.down(KEY_A);
        assert_eq!(states(&events), one("side", ShortcutState::Interrupted));
        assert_eq!(keys.button_up(btn), (vec![], Disposition::Swallow));
        keys.up(KEY_A);
    }
}

#[test]
fn clicks_and_scroll_buttons_interrupt_lone_modifiers_but_leave_combinations_alone() {
    for (modifier, keycode) in [
        (ModifierKey::LeftShift, kc::LEFT_SHIFT),
        (ModifierKey::LeftControl, kc::LEFT_CONTROL),
        (ModifierKey::LeftAlt, kc::LEFT_ALT),
        (ModifierKey::LeftMeta, kc::LEFT_META),
    ] {
        for btn in [
            button::LEFT,
            button::MIDDLE,
            button::RIGHT,
            button::SCROLL_UP,
            button::SCROLL_DOWN,
            button::SCROLL_LEFT,
            button::SCROLL_RIGHT,
        ] {
            let mut keys = Keys::with(vec![lone("talk", modifier)]);
            keys.down(keycode);
            let (events, disposition) = keys.button_down(btn);
            assert_eq!(
                states(&events),
                one("talk", ShortcutState::Interrupted),
                "{modifier:?} with button {btn}"
            );
            assert_eq!(disposition, Disposition::PassThrough);
            keys.button_up(btn);
            assert_eq!(keys.up(keycode), (vec![], Disposition::PassThrough));
        }

        let mut keys = Keys::with(vec![lone("talk", modifier)]);
        keys.down(keycode);
        let (events, disposition) = keys.scroll();
        assert_eq!(states(&events), one("talk", ShortcutState::Interrupted));
        assert_eq!(disposition, Disposition::PassThrough);
    }

    for (modifier, keycode) in [
        (ModifierKey::LeftShift, kc::LEFT_SHIFT),
        (ModifierKey::CapsLock, kc::CAPS_LOCK),
    ] {
        for btn in [button::LEFT, button::SCROLL_UP] {
            let mut keys = Keys::with(vec![lone_toggle("talk", modifier)]);
            assert!(keys.down(keycode).0.is_empty());
            assert_eq!(keys.button_down(btn), (vec![], Disposition::PassThrough));
            keys.button_up(btn);
            assert_eq!(keys.up(keycode), (vec![], Disposition::PassThrough));
        }
        let mut keys = Keys::with(vec![lone_toggle("talk", modifier)]);
        assert!(keys.down(keycode).0.is_empty());
        assert_eq!(keys.scroll(), (vec![], Disposition::PassThrough));
        assert_eq!(keys.up(keycode), (vec![], Disposition::PassThrough));
    }

    let mut keys = Keys::with(vec![
        combo("combo", &[ModifierKey::LeftControl], KeyCode::Space),
        lone("alt", ModifierKey::RightAlt),
    ]);
    keys.button_down(button::SCROLL_UP);
    let (events, _) = keys.down(kc::RIGHT_ALT);
    assert_eq!(states(&events), one("alt", ShortcutState::Pressed));
    keys.up(kc::RIGHT_ALT);

    keys.down(kc::LEFT_CONTROL);
    keys.down(SPACE);
    assert_eq!(
        keys.button_down(button::SCROLL_DOWN),
        (vec![], Disposition::PassThrough)
    );
    let (events, _) = keys.up(SPACE);
    assert_eq!(states(&events), one("combo", ShortcutState::Released));
}

#[test]
fn interrupting_explicitly_ends_active_press_once() {
    let mut keys = right_alt();
    keys.down(kc::RIGHT_ALT);
    let event = keys.matcher.interrupt(5_000).expect("active press");
    assert_eq!(event.state, ShortcutState::Interrupted);
    assert_eq!(event.timestamp_ms, 5_000);
    assert!(keys.matcher.interrupt(6_000).is_none());
}

#[test]
fn toggle_and_double_tap_lone_modifiers_defer_until_clean_release() {
    for mode in [
        HotkeyTriggerMode::ToggleOnPress,
        HotkeyTriggerMode::DoubleTapToggle,
    ] {
        let binding =
            HotkeyBinding::standalone_modifier(id("talk"), ModifierKey::RightControl, mode);
        let mut keys = Keys::with(vec![binding.clone()]);

        assert_eq!(
            keys.down(kc::RIGHT_CONTROL),
            (vec![], Disposition::PassThrough)
        );
        assert_eq!(
            keys.repeat(kc::RIGHT_CONTROL),
            (vec![], Disposition::PassThrough)
        );
        assert_eq!(keys.down(KEY_E), (vec![], Disposition::PassThrough));
        assert_eq!(keys.up(KEY_E), (vec![], Disposition::PassThrough));
        assert_eq!(
            keys.up(kc::RIGHT_CONTROL),
            (vec![], Disposition::PassThrough)
        );

        assert!(keys.down(kc::RIGHT_CONTROL).0.is_empty());
        assert!(keys.down(kc::LEFT_SHIFT).0.is_empty());
        keys.up(kc::LEFT_SHIFT);
        assert!(keys.up(kc::RIGHT_CONTROL).0.is_empty());

        assert!(keys.down(kc::RIGHT_CONTROL).0.is_empty());
        assert!(keys.button_down(button::LEFT).0.is_empty());
        keys.button_up(button::LEFT);
        assert!(keys.up(kc::RIGHT_CONTROL).0.is_empty());

        assert!(keys.down(kc::RIGHT_CONTROL).0.is_empty());
        assert!(keys.scroll().0.is_empty());
        assert!(keys.up(kc::RIGHT_CONTROL).0.is_empty());

        assert!(keys.down(kc::RIGHT_CONTROL).0.is_empty());
        assert!(keys.matcher.interrupt(keys.now).is_none());
        assert!(keys.up(kc::RIGHT_CONTROL).0.is_empty());

        assert!(keys.down(kc::RIGHT_CONTROL).0.is_empty());
        assert!(keys.matcher.unregister(&id("talk")));
        assert!(keys.matcher.take_pending().is_empty());

        let mut keys = Keys::with(vec![binding]);
        assert!(keys.down(kc::RIGHT_CONTROL).0.is_empty());
        let pressed_at = keys.now;
        assert!(keys.repeat(kc::RIGHT_CONTROL).0.is_empty());
        let (events, disposition) = keys.up(kc::RIGHT_CONTROL);
        let released_at = keys.now;
        assert_eq!(disposition, Disposition::PassThrough);
        assert_eq!(
            states(&events),
            vec![
                ("talk".to_owned(), ShortcutState::Pressed),
                ("talk".to_owned(), ShortcutState::Released),
            ]
        );
        assert_eq!(events[0].timestamp_ms, pressed_at);
        assert_eq!(events[1].timestamp_ms, released_at);
    }
}
