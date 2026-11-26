mod support;

use dictation_types::{HotkeyTriggerMode, KeyCode, ModifierKey, ShortcutState};
use platform_windows::keys::vk;
use platform_windows::{Disposition, HookAction, MouseButton};
use support::*;

fn right_alt() -> Keys {
    Keys::with(vec![lone("talk", ModifierKey::RightAlt)])
}

#[test]
fn lone_modifiers_pass_through_and_distinguish_sides() {
    let cases = [
        (
            ModifierKey::LeftShift,
            vk::LEFT_SHIFT,
            vk::RIGHT_SHIFT,
            false,
        ),
        (
            ModifierKey::RightShift,
            vk::RIGHT_SHIFT,
            vk::LEFT_SHIFT,
            false,
        ),
        (
            ModifierKey::LeftControl,
            vk::LEFT_CONTROL,
            vk::RIGHT_CONTROL,
            false,
        ),
        (
            ModifierKey::RightControl,
            vk::RIGHT_CONTROL,
            vk::LEFT_CONTROL,
            false,
        ),
        (ModifierKey::LeftAlt, vk::LEFT_ALT, vk::RIGHT_ALT, true),
        (ModifierKey::RightAlt, vk::RIGHT_ALT, vk::LEFT_ALT, true),
        (ModifierKey::LeftMeta, vk::LEFT_WIN, vk::RIGHT_WIN, true),
        (ModifierKey::RightMeta, vk::RIGHT_WIN, vk::LEFT_WIN, true),
    ];
    for (modifier, wanted, wrong, expects_mask) in cases {
        let mut keys = Keys::with(vec![lone("talk", modifier)]);
        let (events, action) = keys.key_down(wrong);
        assert!(
            events.is_empty(),
            "{modifier:?} must not trigger on wrong side"
        );
        assert_eq!(action, HookAction::pass_through());
        keys.key_up(wrong);

        let (events, action) = keys.key_down(wanted);
        assert_eq!(states(&events), one("talk", ShortcutState::Pressed));
        assert_eq!(events[0].timestamp_ms, keys.now);
        assert_eq!(action, HookAction::pass_through());

        for _ in 0..3 {
            let (events, action) = keys.key_down(wanted);
            assert!(events.is_empty(), "auto-repeat must be ignored");
            assert_eq!(action, HookAction::pass_through());
        }

        let (events, action) = keys.key_up(wanted);
        assert_eq!(states(&events), one("talk", ShortcutState::Released));
        assert_eq!(action.disposition, Disposition::PassThrough);
        assert_eq!(
            action.mask_menu, expects_mask,
            "menu mask expectation for {modifier:?}"
        );
    }
}

#[test]
fn lone_win_masks_start_menu_in_every_trigger_mode() {
    for mode in [
        HotkeyTriggerMode::HoldToTalk,
        HotkeyTriggerMode::ToggleOnPress,
        HotkeyTriggerMode::DoubleTapToggle,
    ] {
        let binding = dictation_types::HotkeyBinding::standalone_modifier(
            id("win"),
            ModifierKey::LeftMeta,
            mode,
        );
        let mut keys = Keys::with(vec![binding]);
        let (down_events, down_action) = keys.key_down(vk::LEFT_WIN);
        assert_eq!(down_action, HookAction::pass_through());
        let (up_events, up_action) = keys.key_up(vk::LEFT_WIN);
        if mode == HotkeyTriggerMode::HoldToTalk {
            assert_eq!(states(&down_events), one("win", ShortcutState::Pressed));
            assert_eq!(states(&up_events), one("win", ShortcutState::Released));
        } else {
            assert!(down_events.is_empty(), "{mode:?}");
            assert_eq!(
                states(&up_events),
                vec![
                    ("win".to_owned(), ShortcutState::Pressed),
                    ("win".to_owned(), ShortcutState::Released),
                ],
                "{mode:?}"
            );
        }
        assert_eq!(
            up_action,
            HookAction::pass_through_with_menu_mask(),
            "{mode:?}"
        );
    }
}

#[test]
fn typing_a_key_with_a_lone_modifier_interrupts_without_menu_mask() {
    for (modifier, mod_vk) in [
        (ModifierKey::LeftMeta, vk::LEFT_WIN),
        (ModifierKey::RightAlt, vk::RIGHT_ALT),
    ] {
        let mut keys = Keys::with(vec![lone("talk", modifier)]);
        keys.key_down(mod_vk);
        let (events, action) = keys.key_down(KEY_E);
        assert_eq!(states(&events), one("talk", ShortcutState::Interrupted));
        assert_eq!(action, HookAction::pass_through());
        assert_eq!(keys.key_up(KEY_E), (vec![], HookAction::pass_through()));
        let (events, action) = keys.key_up(mod_vk);
        assert!(events.is_empty(), "no release after an interruption");
        assert_eq!(action, HookAction::pass_through());
    }
}

#[test]
fn another_modifier_joining_interrupts_a_lone_modifier() {
    for other_vk in [vk::LEFT_SHIFT, vk::LEFT_ALT] {
        let mut keys = right_alt();
        keys.key_down(vk::RIGHT_ALT);
        let (events, action) = keys.key_down(other_vk);
        assert_eq!(states(&events), one("talk", ShortcutState::Interrupted));
        assert_eq!(action, HookAction::pass_through());
    }
}

#[test]
fn lone_modifier_pressed_while_something_else_is_held_does_not_press() {
    let mut keys = right_alt();
    keys.key_down(vk::LEFT_SHIFT);
    assert!(keys.key_down(vk::RIGHT_ALT).0.is_empty());
    keys.key_up(vk::RIGHT_ALT);
    keys.key_up(vk::LEFT_SHIFT);

    keys.key_down(KEY_A);
    assert!(keys.key_down(vk::RIGHT_ALT).0.is_empty());
    keys.key_up(vk::RIGHT_ALT);
    keys.key_up(KEY_A);

    keys.mouse_down(MouseButton::Left);
    assert!(keys.key_down(vk::RIGHT_ALT).0.is_empty());
}

#[test]
fn lone_modifier_and_combination_on_the_same_modifier_both_work() {
    let mut keys = Keys::with(vec![
        lone("lone", ModifierKey::RightAlt),
        combo("combo", &[ModifierKey::RightAlt], KeyCode::Space),
    ]);
    keys.key_down(vk::RIGHT_ALT);
    let (events, action) = keys.key_down(SPACE);
    assert_eq!(
        states(&events),
        vec![
            ("lone".to_owned(), ShortcutState::Interrupted),
            ("combo".to_owned(), ShortcutState::Pressed),
        ]
    );
    assert_eq!(action, HookAction::swallow());
}

#[test]
fn caps_lock_taps_on_each_fresh_press_ignores_repeats_and_passes_through() {
    let mut keys = Keys::with(vec![lone_toggle("toggle", ModifierKey::CapsLock)]);
    let tap = vec![
        ("toggle".to_owned(), ShortcutState::Pressed),
        ("toggle".to_owned(), ShortcutState::Released),
    ];

    let (events, action) = keys.key_down(vk::CAPS_LOCK);
    assert_eq!(states(&events), tap);
    assert_eq!(action, HookAction::pass_through());

    for _ in 0..3 {
        assert_eq!(
            keys.key_down(vk::CAPS_LOCK),
            (vec![], HookAction::pass_through())
        );
    }
    assert_eq!(
        keys.key_up(vk::CAPS_LOCK),
        (vec![], HookAction::pass_through())
    );

    let (events, action) = keys.key_down(vk::CAPS_LOCK);
    assert_eq!(states(&events), tap);
    assert_eq!(action, HookAction::pass_through());
    keys.key_up(vk::CAPS_LOCK);

    keys.key_down(vk::LEFT_SHIFT);
    assert!(keys.key_down(vk::CAPS_LOCK).0.is_empty());
    keys.key_up(vk::CAPS_LOCK);
    keys.key_up(vk::LEFT_SHIFT);
}

#[test]
fn holding_caps_lock_blocks_a_lone_modifier() {
    let mut keys = Keys::with(vec![lone("talk", ModifierKey::RightAlt)]);
    keys.key_down(vk::CAPS_LOCK);
    assert!(keys.key_down(vk::RIGHT_ALT).0.is_empty());
    keys.key_up(vk::RIGHT_ALT);
    keys.key_up(vk::CAPS_LOCK);

    let (events, _) = keys.key_down(vk::RIGHT_ALT);
    assert_eq!(states(&events), one("talk", ShortcutState::Pressed));
}

#[test]
fn mouse_side_buttons_swallow_and_report_press_and_release() {
    for (modifier, button, other) in [
        (
            ModifierKey::MouseSideBack,
            MouseButton::SideBack,
            MouseButton::SideForward,
        ),
        (
            ModifierKey::MouseSideForward,
            MouseButton::SideForward,
            MouseButton::SideBack,
        ),
    ] {
        let mut keys = Keys::with(vec![lone("talk", modifier)]);
        let (events, action) = keys.mouse_down(button);
        assert_eq!(states(&events), one("talk", ShortcutState::Pressed));
        assert_eq!(action, HookAction::swallow());
        let (events, action) = keys.mouse_up(button);
        assert_eq!(states(&events), one("talk", ShortcutState::Released));
        assert_eq!(action, HookAction::swallow());

        assert_eq!(keys.mouse_down(other), (vec![], HookAction::pass_through()));
        assert_eq!(keys.mouse_up(other), (vec![], HookAction::pass_through()));
        assert_eq!(
            keys.mouse_down(MouseButton::Middle),
            (vec![], HookAction::pass_through())
        );
    }
}

#[test]
fn key_during_held_mouse_side_button_interrupts_and_release_stays_swallowed() {
    let mut keys = Keys::with(vec![lone("talk", ModifierKey::MouseSideForward)]);
    keys.mouse_down(MouseButton::SideForward);
    let (events, action) = keys.key_down(KEY_A);
    assert_eq!(states(&events), one("talk", ShortcutState::Interrupted));
    assert_eq!(action, HookAction::pass_through());
    let (events, action) = keys.mouse_up(MouseButton::SideForward);
    assert!(events.is_empty());
    assert_eq!(action, HookAction::swallow());
}

#[test]
fn click_or_scroll_interrupts_lone_modifier_but_leaves_combination_alone() {
    for (modifier, mod_vk) in [
        (ModifierKey::LeftShift, vk::LEFT_SHIFT),
        (ModifierKey::LeftControl, vk::LEFT_CONTROL),
        (ModifierKey::LeftAlt, vk::LEFT_ALT),
        (ModifierKey::LeftMeta, vk::LEFT_WIN),
    ] {
        for button in [MouseButton::Left, MouseButton::Right, MouseButton::Middle] {
            let mut keys = Keys::with(vec![lone("talk", modifier)]);
            keys.key_down(mod_vk);
            let (events, action) = keys.mouse_down(button);
            assert_eq!(states(&events), one("talk", ShortcutState::Interrupted));
            assert_eq!(action, HookAction::pass_through());
            let (events, action) = keys.key_up(mod_vk);
            assert!(events.is_empty());
            assert_eq!(action, HookAction::pass_through());
        }
        let mut keys = Keys::with(vec![lone("talk", modifier)]);
        keys.key_down(mod_vk);
        let (events, action) = keys.scroll();
        assert_eq!(states(&events), one("talk", ShortcutState::Interrupted));
        assert_eq!(action, HookAction::pass_through());
    }

    let mut keys = Keys::with(vec![combo(
        "talk",
        &[ModifierKey::LeftControl],
        KeyCode::Space,
    )]);
    keys.key_down(vk::LEFT_CONTROL);
    keys.key_down(SPACE);
    assert_eq!(keys.scroll(), (vec![], HookAction::pass_through()));
    assert_eq!(
        states(&keys.key_up(SPACE).0),
        one("talk", ShortcutState::Released)
    );
}

#[test]
fn shortcut_key_still_held_after_combination_ends_blocks_lone_modifier() {
    let mut keys = Keys::with(vec![
        combo("combo", &[ModifierKey::LeftControl], KeyCode::Space),
        lone("lone", ModifierKey::RightAlt),
    ]);
    keys.key_down(vk::LEFT_CONTROL);
    keys.key_down(SPACE);
    assert_eq!(
        states(&keys.key_up(vk::LEFT_CONTROL).0),
        one("combo", ShortcutState::Released)
    );
    assert!(keys.key_down(vk::RIGHT_ALT).0.is_empty());
    keys.key_up(vk::RIGHT_ALT);
    assert_eq!(keys.key_up(SPACE), (vec![], HookAction::swallow()));
    assert_eq!(
        states(&keys.key_down(vk::RIGHT_ALT).0),
        one("lone", ShortcutState::Pressed)
    );
}

#[test]
fn toggle_and_double_tap_lone_modifiers_defer_until_clean_release() {
    for mode in [
        HotkeyTriggerMode::ToggleOnPress,
        HotkeyTriggerMode::DoubleTapToggle,
    ] {
        let binding = dictation_types::HotkeyBinding::standalone_modifier(
            id("talk"),
            ModifierKey::RightControl,
            mode,
        );
        let mut keys = Keys::with(vec![binding.clone()]);
        assert_eq!(
            keys.key_down(vk::RIGHT_CONTROL),
            (vec![], HookAction::pass_through())
        );
        assert_eq!(
            keys.key_down(vk::RIGHT_CONTROL),
            (vec![], HookAction::pass_through())
        );
        assert_eq!(keys.key_down(KEY_E), (vec![], HookAction::pass_through()));
        assert_eq!(keys.key_up(KEY_E), (vec![], HookAction::pass_through()));
        assert_eq!(
            keys.key_up(vk::RIGHT_CONTROL),
            (vec![], HookAction::pass_through())
        );

        assert!(keys.key_down(vk::RIGHT_CONTROL).0.is_empty());
        assert!(keys.key_down(vk::LEFT_SHIFT).0.is_empty());
        keys.key_up(vk::LEFT_SHIFT);
        assert!(keys.key_up(vk::RIGHT_CONTROL).0.is_empty());

        assert!(keys.key_down(vk::RIGHT_CONTROL).0.is_empty());
        assert!(keys.mouse_down(MouseButton::Left).0.is_empty());
        keys.mouse_up(MouseButton::Left);
        assert!(keys.key_up(vk::RIGHT_CONTROL).0.is_empty());

        assert!(keys.key_down(vk::RIGHT_CONTROL).0.is_empty());
        assert!(keys.scroll().0.is_empty());
        assert!(keys.key_up(vk::RIGHT_CONTROL).0.is_empty());

        assert!(keys.key_down(vk::RIGHT_CONTROL).0.is_empty());
        assert!(keys.matcher.interrupt(keys.now).is_none());
        assert!(keys.key_up(vk::RIGHT_CONTROL).0.is_empty());

        assert!(keys.key_down(vk::RIGHT_CONTROL).0.is_empty());
        assert!(keys.matcher.unregister(&id("talk")));
        assert!(keys.matcher.take_pending().is_empty());

        let mut keys = Keys::with(vec![binding]);
        assert!(keys.key_down(vk::RIGHT_CONTROL).0.is_empty());
        let pressed_at = keys.now;
        assert!(keys.key_down(vk::RIGHT_CONTROL).0.is_empty());
        let (events, action) = keys.key_up(vk::RIGHT_CONTROL);
        let released_at = keys.now;
        assert_eq!(action, HookAction::pass_through());
        assert_eq!(
            states(&events),
            vec![
                ("talk".to_owned(), ShortcutState::Pressed),
                ("talk".to_owned(), ShortcutState::Released),
            ]
        );
        assert_eq!(events[0].timestamp_ms, pressed_at);
        assert_eq!(events[1].timestamp_ms, released_at);

        let mut keys = Keys::with(vec![dictation_types::HotkeyBinding::standalone_modifier(
            id("win"),
            ModifierKey::LeftMeta,
            mode,
        )]);
        assert!(keys.key_down(vk::LEFT_WIN).0.is_empty());
        assert_eq!(keys.key_down(KEY_E), (vec![], HookAction::pass_through()));
        keys.key_up(KEY_E);
        assert_eq!(
            keys.key_up(vk::LEFT_WIN),
            (vec![], HookAction::pass_through())
        );

        assert!(keys.key_down(vk::LEFT_WIN).0.is_empty());
        let pressed_at = keys.now;
        let (events, action) = keys.key_up(vk::LEFT_WIN);
        let released_at = keys.now;
        assert_eq!(action, HookAction::pass_through_with_menu_mask());
        assert_eq!(
            states(&events),
            vec![
                ("win".to_owned(), ShortcutState::Pressed),
                ("win".to_owned(), ShortcutState::Released),
            ]
        );
        assert_eq!(events[0].timestamp_ms, pressed_at);
        assert_eq!(events[1].timestamp_ms, released_at);
    }
}
