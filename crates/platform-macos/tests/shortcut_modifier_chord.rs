mod support;

use dictation_types::{KeyCode, ModifierKey, ShortcutState};
use platform_macos::keys::{flags, vk};
use platform_macos::{Disposition, InputKind};
use support::*;

fn ctrl_cmd() -> Keys {
    Keys::with(vec![chord(
        "talk",
        &[ModifierKey::LeftControl, ModifierKey::LeftMeta],
    )])
}

#[test]
fn pressing_all_modifiers_in_either_order_presses_and_releasing_either_releases() {
    let mut keys = ctrl_cmd();
    let (events, disposition) = keys.modifier(vk::CONTROL, LEFT_CONTROL);
    assert!(events.is_empty());
    assert_eq!(disposition, Disposition::PassThrough);

    let (events, disposition) = keys.modifier(vk::COMMAND, LEFT_CONTROL | LEFT_COMMAND);
    assert_eq!(states(&events), one("talk", ShortcutState::Pressed));
    assert_eq!(disposition, Disposition::PassThrough);

    let (events, disposition) = keys.modifier(vk::COMMAND, LEFT_CONTROL);
    assert_eq!(states(&events), one("talk", ShortcutState::Released));
    assert_eq!(disposition, Disposition::PassThrough);

    let (events, _) = keys.modifier(vk::CONTROL, 0);
    assert!(events.is_empty());

    let (events, _) = keys.modifier(vk::COMMAND, LEFT_COMMAND);
    assert!(events.is_empty());
    let (events, _) = keys.modifier(vk::CONTROL, LEFT_COMMAND | LEFT_CONTROL);
    assert_eq!(states(&events), one("talk", ShortcutState::Pressed));
    let (events, _) = keys.modifier(vk::CONTROL, LEFT_COMMAND);
    assert_eq!(states(&events), one("talk", ShortcutState::Released));
    let (events, _) = keys.modifier(vk::COMMAND, 0);
    assert!(events.is_empty());
}

#[test]
fn opposite_side_modifiers_do_not_trigger_chord() {
    let mut keys = ctrl_cmd();
    keys.modifier(vk::RIGHT_CONTROL, RIGHT_CONTROL);
    let (events, _) = keys.modifier(vk::COMMAND, RIGHT_CONTROL | LEFT_COMMAND);
    assert!(events.is_empty());
    keys.modifier(vk::COMMAND, RIGHT_CONTROL);
    keys.modifier(vk::RIGHT_CONTROL, 0);

    keys.modifier(vk::CONTROL, LEFT_CONTROL);
    let (events, _) = keys.modifier(vk::RIGHT_COMMAND, LEFT_CONTROL | RIGHT_COMMAND);
    assert!(events.is_empty());
}

#[test]
fn three_modifier_chord_requires_all_three_and_releases_on_first_up() {
    let mut keys = Keys::with(vec![chord(
        "triple",
        &[
            ModifierKey::LeftControl,
            ModifierKey::LeftAlt,
            ModifierKey::LeftShift,
        ],
    )]);
    assert!(keys.modifier(vk::SHIFT, LEFT_SHIFT).0.is_empty());
    assert!(
        keys.modifier(vk::OPTION, LEFT_SHIFT | LEFT_OPTION)
            .0
            .is_empty()
    );
    let (events, _) = keys.modifier(vk::CONTROL, LEFT_SHIFT | LEFT_OPTION | LEFT_CONTROL);
    assert_eq!(states(&events), one("triple", ShortcutState::Pressed));

    let (events, _) = keys.modifier(vk::OPTION, LEFT_SHIFT | LEFT_CONTROL);
    assert_eq!(states(&events), one("triple", ShortcutState::Released));
    assert!(keys.modifier(vk::CONTROL, LEFT_SHIFT).0.is_empty());
    assert!(keys.modifier(vk::SHIFT, 0).0.is_empty());
}

#[test]
fn non_modifier_key_extra_modifier_click_or_scroll_interrupts_chord() {
    let mut keys = ctrl_cmd();
    keys.modifier(vk::CONTROL, LEFT_CONTROL);
    keys.modifier(vk::COMMAND, LEFT_CONTROL | LEFT_COMMAND);
    let (events, disposition) = keys.down(KEY_A, LEFT_CONTROL | LEFT_COMMAND);
    assert_eq!(states(&events), one("talk", ShortcutState::Interrupted));
    assert_eq!(disposition, Disposition::PassThrough);
    keys.up(KEY_A, LEFT_CONTROL | LEFT_COMMAND);
    assert!(keys.modifier(vk::COMMAND, LEFT_CONTROL).0.is_empty());
    assert!(keys.modifier(vk::CONTROL, 0).0.is_empty());

    let mut keys = ctrl_cmd();
    keys.modifier(vk::CONTROL, LEFT_CONTROL);
    keys.modifier(vk::COMMAND, LEFT_CONTROL | LEFT_COMMAND);
    let (events, _) = keys.modifier(vk::SHIFT, LEFT_CONTROL | LEFT_COMMAND | LEFT_SHIFT);
    assert_eq!(states(&events), one("talk", ShortcutState::Interrupted));
    let (events, _) = keys.modifier(vk::SHIFT, LEFT_CONTROL | LEFT_COMMAND);
    assert!(
        events.is_empty(),
        "releasing extra modifier must not re-fire"
    );
    assert!(keys.modifier(vk::COMMAND, LEFT_CONTROL).0.is_empty());
    assert!(keys.modifier(vk::CONTROL, 0).0.is_empty());

    for input in [
        InputKind::MouseDown { button: 0 },
        InputKind::MouseDragged { button: 0 },
        InputKind::Scroll,
    ] {
        let mut keys = ctrl_cmd();
        keys.modifier(vk::CONTROL, LEFT_CONTROL);
        keys.modifier(vk::COMMAND, LEFT_CONTROL | LEFT_COMMAND);
        let (events, disposition) = keys.send(input, LEFT_CONTROL | LEFT_COMMAND);
        assert_eq!(
            states(&events),
            one("talk", ShortcutState::Interrupted),
            "{input:?}"
        );
        assert_eq!(disposition, Disposition::PassThrough);
    }
}

#[test]
fn chord_does_not_trigger_while_another_key_is_held() {
    let mut keys = ctrl_cmd();
    keys.down(KEY_A, 0);
    keys.modifier(vk::CONTROL, LEFT_CONTROL);
    let (events, _) = keys.modifier(vk::COMMAND, LEFT_CONTROL | LEFT_COMMAND);
    assert!(events.is_empty());
    keys.up(KEY_A, LEFT_CONTROL | LEFT_COMMAND);
    assert!(keys.modifier(vk::COMMAND, LEFT_CONTROL).0.is_empty());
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
        states(&keys.modifier(vk::CONTROL, LEFT_CONTROL).0),
        one("lone", ShortcutState::Pressed)
    );
    let (events, _) = keys.modifier(vk::COMMAND, LEFT_CONTROL | LEFT_COMMAND);
    assert_eq!(
        states(&events),
        vec![
            ("lone".to_owned(), ShortcutState::Interrupted),
            ("chord".to_owned(), ShortcutState::Pressed),
        ]
    );

    let (events, disposition) = keys.down(SPACE, LEFT_CONTROL | LEFT_COMMAND);
    assert_eq!(
        states(&events),
        vec![
            ("chord".to_owned(), ShortcutState::Interrupted),
            ("combo".to_owned(), ShortcutState::Pressed),
        ]
    );
    assert_eq!(disposition, Disposition::Swallow);
    assert_eq!(
        states(&keys.up(SPACE, LEFT_CONTROL | LEFT_COMMAND).0),
        one("combo", ShortcutState::Released)
    );
    assert!(keys.modifier(vk::COMMAND, LEFT_CONTROL).0.is_empty());
    assert!(keys.modifier(vk::CONTROL, 0).0.is_empty());

    assert!(keys.modifier(vk::COMMAND, LEFT_COMMAND).0.is_empty());
    assert_eq!(
        states(&keys.modifier(vk::CONTROL, LEFT_COMMAND | LEFT_CONTROL).0),
        one("chord", ShortcutState::Pressed)
    );
    assert_eq!(
        states(&keys.modifier(vk::COMMAND, LEFT_CONTROL).0),
        one("chord", ShortcutState::Released)
    );
    assert_eq!(
        states(&keys.modifier(vk::COMMAND, LEFT_CONTROL | LEFT_COMMAND).0),
        one("chord", ShortcutState::Pressed)
    );
    assert_eq!(
        states(&keys.modifier(vk::CONTROL, LEFT_COMMAND).0),
        one("chord", ShortcutState::Released)
    );
    assert!(keys.modifier(vk::COMMAND, 0).0.is_empty());
}

#[test]
fn fn_chord_triggers_and_passes_fn_through_unlike_standalone_fn() {
    let mut keys = Keys::with(vec![chord(
        "fn-ctrl",
        &[ModifierKey::Fn, ModifierKey::LeftControl],
    )]);
    let (events, disposition) = keys.modifier(vk::FUNCTION, flags::FN);
    assert!(events.is_empty());
    assert_eq!(disposition, Disposition::PassThrough);

    let (events, disposition) = keys.modifier(vk::CONTROL, flags::FN | LEFT_CONTROL);
    assert_eq!(states(&events), one("fn-ctrl", ShortcutState::Pressed));
    assert_eq!(disposition, Disposition::PassThrough);

    let (events, disposition) = keys.modifier(vk::FUNCTION, LEFT_CONTROL);
    assert_eq!(states(&events), one("fn-ctrl", ShortcutState::Released));
    assert_eq!(disposition, Disposition::PassThrough);
}

#[test]
fn toggle_modifier_chord_defers_until_clean_release_and_stays_silent_on_combinations() {
    let binding = chord_toggle("talk", &[ModifierKey::LeftControl, ModifierKey::LeftMeta]);
    let mut keys = Keys::with(vec![binding.clone()]);

    assert_eq!(
        keys.modifier(vk::CONTROL, LEFT_CONTROL),
        (vec![], Disposition::PassThrough)
    );
    assert_eq!(
        keys.modifier(vk::COMMAND, LEFT_CONTROL | LEFT_COMMAND),
        (vec![], Disposition::PassThrough)
    );
    assert_eq!(
        keys.down(KEY_A, LEFT_CONTROL | LEFT_COMMAND),
        (vec![], Disposition::PassThrough)
    );
    assert_eq!(
        keys.up(KEY_A, LEFT_CONTROL | LEFT_COMMAND),
        (vec![], Disposition::PassThrough)
    );
    assert!(keys.modifier(vk::COMMAND, LEFT_CONTROL).0.is_empty());
    assert!(keys.modifier(vk::CONTROL, 0).0.is_empty());

    assert!(keys.modifier(vk::CONTROL, LEFT_CONTROL).0.is_empty());
    assert!(
        keys.modifier(vk::COMMAND, LEFT_CONTROL | LEFT_COMMAND)
            .0
            .is_empty()
    );
    assert!(
        keys.modifier(vk::SHIFT, LEFT_CONTROL | LEFT_COMMAND | LEFT_SHIFT)
            .0
            .is_empty()
    );
    assert!(
        keys.modifier(vk::SHIFT, LEFT_CONTROL | LEFT_COMMAND)
            .0
            .is_empty()
    );
    assert!(keys.modifier(vk::COMMAND, LEFT_CONTROL).0.is_empty());
    assert!(keys.modifier(vk::CONTROL, 0).0.is_empty());

    for input in [
        InputKind::MouseDown { button: 0 },
        InputKind::MouseDragged { button: 0 },
        InputKind::Scroll,
    ] {
        let mut keys = Keys::with(vec![binding.clone()]);
        assert!(keys.modifier(vk::CONTROL, LEFT_CONTROL).0.is_empty());
        assert!(
            keys.modifier(vk::COMMAND, LEFT_CONTROL | LEFT_COMMAND)
                .0
                .is_empty()
        );
        assert_eq!(
            keys.send(input, LEFT_CONTROL | LEFT_COMMAND),
            (vec![], Disposition::PassThrough)
        );
        assert!(keys.modifier(vk::COMMAND, LEFT_CONTROL).0.is_empty());
        assert!(keys.modifier(vk::CONTROL, 0).0.is_empty());
    }

    assert!(keys.modifier(vk::CONTROL, LEFT_CONTROL).0.is_empty());
    assert!(
        keys.modifier(vk::COMMAND, LEFT_CONTROL | LEFT_COMMAND)
            .0
            .is_empty()
    );
    assert!(keys.matcher.interrupt(keys.now).is_none());
    assert!(keys.modifier(vk::COMMAND, LEFT_CONTROL).0.is_empty());
    assert!(keys.modifier(vk::CONTROL, 0).0.is_empty());

    assert!(keys.modifier(vk::CONTROL, LEFT_CONTROL).0.is_empty());
    assert!(
        keys.modifier(vk::COMMAND, LEFT_CONTROL | LEFT_COMMAND)
            .0
            .is_empty()
    );
    assert!(keys.matcher.release_on_disable(keys.now).is_none());
    assert!(keys.modifier(vk::COMMAND, LEFT_CONTROL).0.is_empty());
    assert!(keys.modifier(vk::CONTROL, 0).0.is_empty());

    assert!(keys.modifier(vk::CONTROL, LEFT_CONTROL).0.is_empty());
    assert!(
        keys.modifier(vk::COMMAND, LEFT_CONTROL | LEFT_COMMAND)
            .0
            .is_empty()
    );
    assert!(keys.matcher.unregister(&id("talk")));
    assert!(keys.matcher.take_pending().is_empty());

    let mut keys = Keys::with(vec![binding.clone()]);
    assert!(keys.modifier(vk::CONTROL, LEFT_CONTROL).0.is_empty());
    assert!(
        keys.modifier(vk::COMMAND, LEFT_CONTROL | LEFT_COMMAND)
            .0
            .is_empty()
    );
    let pressed_at = keys.now;
    let (events, disposition) = keys.modifier(vk::COMMAND, LEFT_CONTROL);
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
    assert!(keys.modifier(vk::CONTROL, 0).0.is_empty());

    assert!(keys.modifier(vk::COMMAND, LEFT_COMMAND).0.is_empty());
    assert!(
        keys.modifier(vk::CONTROL, LEFT_COMMAND | LEFT_CONTROL)
            .0
            .is_empty()
    );
    let pressed_at = keys.now;
    let (events, _) = keys.modifier(vk::CONTROL, LEFT_COMMAND);
    let released_at = keys.now;
    assert_eq!(
        states(&events),
        vec![
            ("talk".to_owned(), ShortcutState::Pressed),
            ("talk".to_owned(), ShortcutState::Released),
        ]
    );
    assert_eq!(events[0].timestamp_ms, pressed_at);
    assert_eq!(events[1].timestamp_ms, released_at);
    assert!(keys.modifier(vk::COMMAND, 0).0.is_empty());

    let mut keys = Keys::with(vec![lone_toggle("lone", ModifierKey::LeftControl), binding]);
    assert!(keys.modifier(vk::CONTROL, LEFT_CONTROL).0.is_empty());
    assert!(
        keys.modifier(vk::COMMAND, LEFT_CONTROL | LEFT_COMMAND)
            .0
            .is_empty()
    );
    let (events, _) = keys.modifier(vk::COMMAND, LEFT_CONTROL);
    assert_eq!(
        states(&events),
        vec![
            ("talk".to_owned(), ShortcutState::Pressed),
            ("talk".to_owned(), ShortcutState::Released),
        ]
    );
    assert!(keys.modifier(vk::CONTROL, 0).0.is_empty());
}
