mod support;

use std::sync::{Arc, Mutex};

use dictation_types::{KeyCode, ModifierKey, ShortcutState};
use platform_windows::keys::{VirtualKey, vk};
use platform_windows::{HookAction, KeyState, MouseButton, ShortcutMatcher};
use support::*;

fn ctrl_win() -> Keys {
    Keys::with(vec![chord(
        "talk",
        &[ModifierKey::LeftControl, ModifierKey::LeftMeta],
    )])
}

#[test]
fn pressing_in_either_order_presses_and_releasing_either_releases_with_win_menu_mask() {
    let mut keys = ctrl_win();
    assert_eq!(
        keys.key_down(vk::LEFT_CONTROL),
        (vec![], HookAction::pass_through())
    );
    let (events, action) = keys.key_down(vk::LEFT_WIN);
    assert_eq!(states(&events), one("talk", ShortcutState::Pressed));
    assert_eq!(action, HookAction::pass_through());

    for _ in 0..3 {
        assert_eq!(
            keys.key_down(vk::LEFT_WIN),
            (vec![], HookAction::pass_through())
        );
    }

    let (events, action) = keys.key_up(vk::LEFT_WIN);
    assert_eq!(states(&events), one("talk", ShortcutState::Released));
    assert_eq!(action, HookAction::pass_through_with_menu_mask());
    assert_eq!(
        keys.key_up(vk::LEFT_CONTROL),
        (vec![], HookAction::pass_through())
    );

    let mut keys = ctrl_win();
    keys.key_down(vk::LEFT_CONTROL);
    assert_eq!(
        states(&keys.key_down(vk::LEFT_WIN).0),
        one("talk", ShortcutState::Pressed)
    );
    let (events, action) = keys.key_up(vk::LEFT_CONTROL);
    assert_eq!(states(&events), one("talk", ShortcutState::Released));
    assert_eq!(action, HookAction::pass_through());
    let (events, action) = keys.key_up(vk::LEFT_WIN);
    assert!(events.is_empty());
    assert_eq!(action, HookAction::pass_through_with_menu_mask());

    let mut keys = ctrl_win();
    assert_eq!(
        keys.key_down(vk::LEFT_WIN),
        (vec![], HookAction::pass_through())
    );
    assert_eq!(
        states(&keys.key_down(vk::LEFT_CONTROL).0),
        one("talk", ShortcutState::Pressed)
    );
    let (events, action) = keys.key_up(vk::LEFT_CONTROL);
    assert_eq!(states(&events), one("talk", ShortcutState::Released));
    assert_eq!(action, HookAction::pass_through());
    let (events, action) = keys.key_up(vk::LEFT_WIN);
    assert!(events.is_empty());
    assert_eq!(action, HookAction::pass_through_with_menu_mask());
}

#[test]
fn menu_mask_applies_to_all_win_and_alt_members_and_skips_non_menu_chords() {
    let mut keys = Keys::with(vec![chord(
        "alt-win",
        &[ModifierKey::LeftAlt, ModifierKey::LeftMeta],
    )]);
    keys.key_down(vk::LEFT_ALT);
    assert_eq!(
        states(&keys.key_down(vk::LEFT_WIN).0),
        one("alt-win", ShortcutState::Pressed)
    );
    let (events, action) = keys.key_up(vk::LEFT_ALT);
    assert_eq!(states(&events), one("alt-win", ShortcutState::Released));
    assert_eq!(action, HookAction::pass_through_with_menu_mask());
    let (events, action) = keys.key_up(vk::LEFT_WIN);
    assert!(events.is_empty());
    assert_eq!(action, HookAction::pass_through_with_menu_mask());

    let mut keys = Keys::with(vec![chord(
        "ctrl-shift",
        &[ModifierKey::LeftControl, ModifierKey::LeftShift],
    )]);
    keys.key_down(vk::LEFT_CONTROL);
    assert_eq!(
        states(&keys.key_down(vk::LEFT_SHIFT).0),
        one("ctrl-shift", ShortcutState::Pressed)
    );
    assert_eq!(
        keys.key_up(vk::LEFT_SHIFT),
        (
            vec![dictation_types::ShortcutEvent {
                binding_id: id("ctrl-shift"),
                state: ShortcutState::Released,
                timestamp_ms: keys.now,
            }],
            HookAction::pass_through()
        )
    );
    assert_eq!(
        keys.key_up(vk::LEFT_CONTROL),
        (vec![], HookAction::pass_through())
    );
}

#[test]
fn opposite_side_modifiers_do_not_trigger_chord() {
    let mut keys = ctrl_win();
    keys.key_down(vk::RIGHT_CONTROL);
    assert!(keys.key_down(vk::LEFT_WIN).0.is_empty());
    keys.key_up(vk::LEFT_WIN);
    keys.key_up(vk::RIGHT_CONTROL);

    keys.key_down(vk::LEFT_CONTROL);
    assert!(keys.key_down(vk::RIGHT_WIN).0.is_empty());
}

#[test]
fn non_modifier_key_extra_modifier_click_or_scroll_interrupts_chord() {
    let mut keys = ctrl_win();
    keys.key_down(vk::LEFT_CONTROL);
    keys.key_down(vk::LEFT_WIN);
    let (events, action) = keys.key_down(KEY_E);
    assert_eq!(states(&events), one("talk", ShortcutState::Interrupted));
    assert_eq!(action, HookAction::pass_through());
    keys.key_up(KEY_E);
    assert_eq!(
        keys.key_up(vk::LEFT_CONTROL),
        (vec![], HookAction::pass_through())
    );
    assert_eq!(
        keys.key_up(vk::LEFT_WIN),
        (vec![], HookAction::pass_through())
    );

    let mut keys = ctrl_win();
    keys.key_down(vk::LEFT_CONTROL);
    keys.key_down(vk::LEFT_WIN);
    assert_eq!(
        states(&keys.key_up(vk::LEFT_CONTROL).0),
        one("talk", ShortcutState::Released)
    );
    assert_eq!(keys.key_down(KEY_E), (vec![], HookAction::pass_through()));
    keys.key_up(KEY_E);
    assert_eq!(
        keys.key_up(vk::LEFT_WIN),
        (vec![], HookAction::pass_through())
    );

    let mut keys = ctrl_win();
    keys.key_down(vk::LEFT_CONTROL);
    keys.key_down(vk::LEFT_WIN);
    let (events, action) = keys.key_down(vk::LEFT_SHIFT);
    assert_eq!(states(&events), one("talk", ShortcutState::Interrupted));
    assert_eq!(action, HookAction::pass_through());
    assert_eq!(
        keys.key_up(vk::LEFT_SHIFT),
        (vec![], HookAction::pass_through())
    );
    assert_eq!(
        keys.key_up(vk::LEFT_WIN),
        (vec![], HookAction::pass_through())
    );
    assert_eq!(
        keys.key_up(vk::LEFT_CONTROL),
        (vec![], HookAction::pass_through())
    );

    for button in [MouseButton::Left, MouseButton::Right, MouseButton::Middle] {
        let mut keys = ctrl_win();
        keys.key_down(vk::LEFT_CONTROL);
        keys.key_down(vk::LEFT_WIN);
        let (events, action) = keys.mouse_down(button);
        assert_eq!(states(&events), one("talk", ShortcutState::Interrupted));
        assert_eq!(action, HookAction::pass_through());
        keys.mouse_up(button);
        assert_eq!(
            keys.key_up(vk::LEFT_WIN),
            (vec![], HookAction::pass_through())
        );
        assert_eq!(
            keys.key_up(vk::LEFT_CONTROL),
            (vec![], HookAction::pass_through())
        );
    }

    let mut keys = ctrl_win();
    keys.key_down(vk::LEFT_CONTROL);
    keys.key_down(vk::LEFT_WIN);
    assert_eq!(
        states(&keys.scroll().0),
        one("talk", ShortcutState::Interrupted)
    );
}

#[test]
fn chord_does_not_trigger_while_another_key_or_caps_lock_is_held() {
    let mut keys = ctrl_win();
    keys.key_down(KEY_A);
    keys.key_down(vk::LEFT_CONTROL);
    assert!(keys.key_down(vk::LEFT_WIN).0.is_empty());
    keys.key_up(vk::LEFT_WIN);
    keys.key_up(vk::LEFT_CONTROL);
    keys.key_up(KEY_A);

    keys.key_down(vk::CAPS_LOCK);
    keys.key_down(vk::LEFT_CONTROL);
    assert!(keys.key_down(vk::LEFT_WIN).0.is_empty());
}

#[test]
fn chord_coexists_with_lone_modifier_and_main_key_combination() {
    let mut keys = Keys::with(vec![
        lone("lone", ModifierKey::LeftControl),
        chord("chord", &[ModifierKey::LeftControl, ModifierKey::LeftMeta]),
        combo(
            "combo",
            &[ModifierKey::LeftControl, ModifierKey::LeftMeta],
            KeyCode::Space,
        ),
    ]);

    assert_eq!(
        states(&keys.key_down(vk::LEFT_CONTROL).0),
        one("lone", ShortcutState::Pressed)
    );
    assert_eq!(
        states(&keys.key_down(vk::LEFT_WIN).0),
        vec![
            ("lone".to_owned(), ShortcutState::Interrupted),
            ("chord".to_owned(), ShortcutState::Pressed),
        ]
    );
    let (events, action) = keys.key_down(SPACE);
    assert_eq!(
        states(&events),
        vec![
            ("chord".to_owned(), ShortcutState::Interrupted),
            ("combo".to_owned(), ShortcutState::Pressed),
        ]
    );
    assert_eq!(action, HookAction::swallow());
    assert_eq!(
        states(&keys.key_up(SPACE).0),
        one("combo", ShortcutState::Released)
    );
    assert_eq!(
        keys.key_up(vk::LEFT_WIN),
        (vec![], HookAction::pass_through_with_menu_mask())
    );
    assert_eq!(
        keys.key_up(vk::LEFT_CONTROL),
        (vec![], HookAction::pass_through())
    );

    assert!(keys.key_down(vk::LEFT_WIN).0.is_empty());
    assert_eq!(
        states(&keys.key_down(vk::LEFT_CONTROL).0),
        one("chord", ShortcutState::Pressed)
    );
    let (events, action) = keys.key_up(vk::LEFT_WIN);
    assert_eq!(states(&events), one("chord", ShortcutState::Released));
    assert_eq!(action, HookAction::pass_through_with_menu_mask());

    assert_eq!(
        states(&keys.key_down(vk::LEFT_WIN).0),
        one("chord", ShortcutState::Pressed)
    );
    let (events, action) = keys.key_up(vk::LEFT_CONTROL);
    assert_eq!(states(&events), one("chord", ShortcutState::Released));
    assert_eq!(action, HookAction::pass_through());
    let (events, action) = keys.key_up(vk::LEFT_WIN);
    assert!(events.is_empty());
    assert_eq!(action, HookAction::pass_through_with_menu_mask());
}

#[derive(Clone, Default)]
struct Hardware(Arc<Mutex<Vec<VirtualKey>>>);

impl KeyState for Hardware {
    fn key_down(&self, key: VirtualKey) -> bool {
        self.0.lock().unwrap().contains(&key)
    }

    fn button_down(&self, _button: MouseButton) -> bool {
        false
    }
}

#[test]
fn missed_win_release_does_not_leave_stale_menu_mask_on_later_standalone_win_press() {
    let hardware = Hardware::default();
    let mut matcher = ShortcutMatcher::with_key_state(Box::new(hardware.clone()));
    matcher
        .register(chord(
            "talk",
            &[ModifierKey::LeftControl, ModifierKey::LeftMeta],
        ))
        .unwrap();
    let mut keys = Keys { matcher, now: 1000 };

    hardware.0.lock().unwrap().push(vk::LEFT_CONTROL);
    keys.key_down(vk::LEFT_CONTROL);
    hardware.0.lock().unwrap().push(vk::LEFT_WIN);
    assert_eq!(
        states(&keys.key_down(vk::LEFT_WIN).0),
        one("talk", ShortcutState::Pressed)
    );
    hardware
        .0
        .lock()
        .unwrap()
        .retain(|k| *k != vk::LEFT_CONTROL);
    assert_eq!(
        states(&keys.key_up(vk::LEFT_CONTROL).0),
        one("talk", ShortcutState::Released)
    );

    hardware.0.lock().unwrap().clear();

    assert_eq!(
        keys.key_down(vk::LEFT_WIN),
        (vec![], HookAction::pass_through())
    );
    hardware.0.lock().unwrap().push(vk::LEFT_WIN);
    hardware.0.lock().unwrap().clear();
    assert_eq!(
        keys.key_up(vk::LEFT_WIN),
        (vec![], HookAction::pass_through())
    );
}

#[test]
fn toggle_modifier_chord_defers_until_clean_release_and_masks_menu_only_on_clean_tap() {
    let binding = chord_toggle("talk", &[ModifierKey::LeftControl, ModifierKey::LeftMeta]);
    let mut keys = Keys::with(vec![binding.clone()]);

    assert_eq!(
        keys.key_down(vk::LEFT_CONTROL),
        (vec![], HookAction::pass_through())
    );
    assert_eq!(
        keys.key_down(vk::LEFT_WIN),
        (vec![], HookAction::pass_through())
    );
    assert_eq!(
        keys.key_down(vk::LEFT_WIN),
        (vec![], HookAction::pass_through())
    );
    assert_eq!(keys.key_down(KEY_E), (vec![], HookAction::pass_through()));
    assert_eq!(keys.key_up(KEY_E), (vec![], HookAction::pass_through()));
    assert_eq!(
        keys.key_up(vk::LEFT_WIN),
        (vec![], HookAction::pass_through())
    );
    assert_eq!(
        keys.key_up(vk::LEFT_CONTROL),
        (vec![], HookAction::pass_through())
    );

    let mut assert_silent_cancel = |cancel: &mut dyn FnMut(&mut Keys)| {
        assert!(keys.key_down(vk::LEFT_CONTROL).0.is_empty());
        assert!(keys.key_down(vk::LEFT_WIN).0.is_empty());
        cancel(&mut keys);
        assert_eq!(
            keys.key_up(vk::LEFT_WIN),
            (vec![], HookAction::pass_through())
        );
        assert_eq!(
            keys.key_up(vk::LEFT_CONTROL),
            (vec![], HookAction::pass_through())
        );
    };
    assert_silent_cancel(&mut |keys| {
        assert!(keys.key_down(vk::LEFT_SHIFT).0.is_empty());
        keys.key_up(vk::LEFT_SHIFT);
    });
    assert_silent_cancel(&mut |keys| {
        assert!(keys.mouse_down(MouseButton::Left).0.is_empty());
        keys.mouse_up(MouseButton::Left);
    });
    assert_silent_cancel(&mut |keys| {
        assert!(keys.scroll().0.is_empty());
    });
    assert_silent_cancel(&mut |keys| {
        assert!(keys.matcher.interrupt(keys.now).is_none());
    });

    assert!(keys.key_down(vk::LEFT_CONTROL).0.is_empty());
    assert!(keys.key_down(vk::LEFT_WIN).0.is_empty());
    assert!(keys.matcher.unregister(&id("talk")));
    assert!(keys.matcher.take_pending().is_empty());

    let mut keys = Keys::with(vec![binding.clone()]);
    assert!(keys.key_down(vk::LEFT_CONTROL).0.is_empty());
    assert!(keys.key_down(vk::LEFT_WIN).0.is_empty());
    let pressed_at = keys.now;
    assert!(keys.key_down(vk::LEFT_WIN).0.is_empty());
    let (events, action) = keys.key_up(vk::LEFT_WIN);
    let released_at = keys.now;
    assert_eq!(action, HookAction::pass_through_with_menu_mask());
    assert_eq!(
        states(&events),
        vec![
            ("talk".to_owned(), ShortcutState::Pressed),
            ("talk".to_owned(), ShortcutState::Released),
        ]
    );
    assert_eq!(events[0].timestamp_ms, pressed_at);
    assert_eq!(events[1].timestamp_ms, released_at);
    assert_eq!(
        keys.key_up(vk::LEFT_CONTROL),
        (vec![], HookAction::pass_through())
    );

    assert!(keys.key_down(vk::LEFT_WIN).0.is_empty());
    assert!(keys.key_down(vk::LEFT_CONTROL).0.is_empty());
    let pressed_at = keys.now;
    let (events, action) = keys.key_up(vk::LEFT_CONTROL);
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
    assert_eq!(
        keys.key_up(vk::LEFT_WIN),
        (vec![], HookAction::pass_through_with_menu_mask())
    );

    let mut keys = Keys::with(vec![lone_toggle("lone", ModifierKey::LeftControl), binding]);
    assert!(keys.key_down(vk::LEFT_CONTROL).0.is_empty());
    assert!(keys.key_down(vk::LEFT_WIN).0.is_empty());
    let (events, action) = keys.key_up(vk::LEFT_WIN);
    assert_eq!(action, HookAction::pass_through_with_menu_mask());
    assert_eq!(
        states(&events),
        vec![
            ("talk".to_owned(), ShortcutState::Pressed),
            ("talk".to_owned(), ShortcutState::Released),
        ]
    );
    assert_eq!(
        keys.key_up(vk::LEFT_CONTROL),
        (vec![], HookAction::pass_through())
    );
}
