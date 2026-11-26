mod support;

use dictation_types::{KeyCode, ModifierKey, ShortcutState};
use platform_linux::x11::Disposition;
use platform_linux::x11::keys::{button, kc};
use support::*;

fn ctrl_super() -> Keys {
    Keys::with(vec![chord(
        "talk",
        &[ModifierKey::LeftControl, ModifierKey::LeftMeta],
    )])
}

#[test]
fn pressing_in_either_order_presses_and_releasing_either_releases_without_swallowing() {
    let mut keys = ctrl_super();
    assert_eq!(
        keys.down(kc::LEFT_CONTROL),
        (vec![], Disposition::PassThrough)
    );
    let (events, disposition) = keys.down(kc::LEFT_META);
    assert_eq!(states(&events), one("talk", ShortcutState::Pressed));
    assert_eq!(events[0].timestamp_ms, keys.now);
    assert_eq!(disposition, Disposition::PassThrough);

    assert_eq!(
        keys.repeat(kc::LEFT_META),
        (vec![], Disposition::PassThrough)
    );
    assert_eq!(
        keys.repeat(kc::LEFT_CONTROL),
        (vec![], Disposition::PassThrough)
    );

    let (events, disposition) = keys.up(kc::LEFT_META);
    assert_eq!(states(&events), one("talk", ShortcutState::Released));
    assert_eq!(disposition, Disposition::PassThrough);
    assert_eq!(
        keys.up(kc::LEFT_CONTROL),
        (vec![], Disposition::PassThrough)
    );

    assert_eq!(keys.down(kc::LEFT_META), (vec![], Disposition::PassThrough));
    let (events, disposition) = keys.down(kc::LEFT_CONTROL);
    assert_eq!(states(&events), one("talk", ShortcutState::Pressed));
    assert_eq!(disposition, Disposition::PassThrough);

    let (events, disposition) = keys.up(kc::LEFT_CONTROL);
    assert_eq!(states(&events), one("talk", ShortcutState::Released));
    assert_eq!(disposition, Disposition::PassThrough);
    assert_eq!(keys.up(kc::LEFT_META), (vec![], Disposition::PassThrough));
}

#[test]
fn opposite_side_modifiers_do_not_trigger_chord() {
    let mut keys = ctrl_super();
    keys.down(kc::RIGHT_CONTROL);
    assert_eq!(keys.down(kc::LEFT_META), (vec![], Disposition::PassThrough));
    keys.up(kc::LEFT_META);
    keys.up(kc::RIGHT_CONTROL);

    keys.down(kc::LEFT_CONTROL);
    assert_eq!(
        keys.down(kc::RIGHT_META),
        (vec![], Disposition::PassThrough)
    );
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
    assert_eq!(
        keys.down(kc::LEFT_SHIFT),
        (vec![], Disposition::PassThrough)
    );
    assert_eq!(keys.down(kc::LEFT_ALT), (vec![], Disposition::PassThrough));
    let (events, _) = keys.down(kc::LEFT_CONTROL);
    assert_eq!(states(&events), one("triple", ShortcutState::Pressed));

    let (events, _) = keys.up(kc::LEFT_ALT);
    assert_eq!(states(&events), one("triple", ShortcutState::Released));
    assert_eq!(
        keys.up(kc::LEFT_CONTROL),
        (vec![], Disposition::PassThrough)
    );
    assert_eq!(keys.up(kc::LEFT_SHIFT), (vec![], Disposition::PassThrough));
}

#[test]
fn non_modifier_key_extra_modifier_click_or_scroll_interrupts_chord() {
    let mut keys = ctrl_super();
    keys.down(kc::LEFT_CONTROL);
    keys.down(kc::LEFT_META);
    let (events, disposition) = keys.down(KEY_A);
    assert_eq!(states(&events), one("talk", ShortcutState::Interrupted));
    assert_eq!(disposition, Disposition::PassThrough);
    keys.up(KEY_A);
    assert_eq!(keys.up(kc::LEFT_META), (vec![], Disposition::PassThrough));
    assert_eq!(
        keys.up(kc::LEFT_CONTROL),
        (vec![], Disposition::PassThrough)
    );

    let mut keys = ctrl_super();
    keys.down(kc::LEFT_CONTROL);
    keys.down(kc::LEFT_META);
    let (events, disposition) = keys.down(kc::LEFT_SHIFT);
    assert_eq!(states(&events), one("talk", ShortcutState::Interrupted));
    assert_eq!(disposition, Disposition::PassThrough);
    assert_eq!(keys.up(kc::LEFT_SHIFT), (vec![], Disposition::PassThrough));
    assert_eq!(keys.up(kc::LEFT_META), (vec![], Disposition::PassThrough));
    assert_eq!(
        keys.up(kc::LEFT_CONTROL),
        (vec![], Disposition::PassThrough)
    );

    for btn in [button::LEFT, button::RIGHT, button::SCROLL_UP] {
        let mut keys = ctrl_super();
        keys.down(kc::LEFT_CONTROL);
        keys.down(kc::LEFT_META);
        let (events, disposition) = keys.button_down(btn);
        assert_eq!(
            states(&events),
            one("talk", ShortcutState::Interrupted),
            "button {btn}"
        );
        assert_eq!(disposition, Disposition::PassThrough);
        keys.button_up(btn);
    }

    let mut keys = ctrl_super();
    keys.down(kc::LEFT_CONTROL);
    keys.down(kc::LEFT_META);
    assert_eq!(
        states(&keys.scroll().0),
        one("talk", ShortcutState::Interrupted)
    );
}

#[test]
fn chord_does_not_trigger_while_another_key_or_button_is_held() {
    let mut keys = ctrl_super();
    keys.down(KEY_A);
    keys.down(kc::LEFT_CONTROL);
    assert_eq!(keys.down(kc::LEFT_META), (vec![], Disposition::PassThrough));
    keys.up(kc::LEFT_META);
    keys.up(kc::LEFT_CONTROL);
    keys.up(KEY_A);

    keys.button_down(button::LEFT);
    keys.down(kc::LEFT_CONTROL);
    assert_eq!(keys.down(kc::LEFT_META), (vec![], Disposition::PassThrough));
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
        states(&keys.down(kc::LEFT_CONTROL).0),
        one("lone", ShortcutState::Pressed)
    );
    let (events, disposition) = keys.down(kc::LEFT_META);
    assert_eq!(
        states(&events),
        vec![
            ("lone".to_owned(), ShortcutState::Interrupted),
            ("chord".to_owned(), ShortcutState::Pressed),
        ]
    );
    assert_eq!(disposition, Disposition::PassThrough);

    let (events, disposition) = keys.down(SPACE);
    assert_eq!(
        states(&events),
        vec![
            ("chord".to_owned(), ShortcutState::Interrupted),
            ("combo".to_owned(), ShortcutState::Pressed),
        ]
    );
    assert_eq!(disposition, Disposition::Swallow);
    assert_eq!(
        states(&keys.up(SPACE).0),
        one("combo", ShortcutState::Released)
    );
    assert_eq!(keys.up(kc::LEFT_META), (vec![], Disposition::PassThrough));
    assert_eq!(
        keys.up(kc::LEFT_CONTROL),
        (vec![], Disposition::PassThrough)
    );

    assert_eq!(keys.down(kc::LEFT_META), (vec![], Disposition::PassThrough));
    assert_eq!(
        states(&keys.down(kc::LEFT_CONTROL).0),
        one("chord", ShortcutState::Pressed)
    );
    assert_eq!(
        states(&keys.up(kc::LEFT_META).0),
        one("chord", ShortcutState::Released)
    );
    assert_eq!(
        states(&keys.down(kc::LEFT_META).0),
        one("chord", ShortcutState::Pressed)
    );
    assert_eq!(
        states(&keys.up(kc::LEFT_CONTROL).0),
        one("chord", ShortcutState::Released)
    );
    assert_eq!(keys.up(kc::LEFT_META), (vec![], Disposition::PassThrough));
}

#[test]
fn toggle_modifier_chord_defers_until_clean_release_and_stays_silent_on_combinations() {
    let binding = chord_toggle("talk", &[ModifierKey::LeftControl, ModifierKey::LeftMeta]);
    let mut keys = Keys::with(vec![binding.clone()]);

    assert_eq!(
        keys.down(kc::LEFT_CONTROL),
        (vec![], Disposition::PassThrough)
    );
    assert_eq!(keys.down(kc::LEFT_META), (vec![], Disposition::PassThrough));
    assert_eq!(
        keys.repeat(kc::LEFT_META),
        (vec![], Disposition::PassThrough)
    );
    assert_eq!(keys.down(KEY_A), (vec![], Disposition::PassThrough));
    assert_eq!(keys.up(KEY_A), (vec![], Disposition::PassThrough));
    assert_eq!(keys.up(kc::LEFT_META), (vec![], Disposition::PassThrough));
    assert_eq!(
        keys.up(kc::LEFT_CONTROL),
        (vec![], Disposition::PassThrough)
    );

    assert!(keys.down(kc::LEFT_CONTROL).0.is_empty());
    assert!(keys.down(kc::LEFT_META).0.is_empty());
    assert!(keys.down(kc::LEFT_SHIFT).0.is_empty());
    keys.up(kc::LEFT_SHIFT);
    assert!(keys.up(kc::LEFT_META).0.is_empty());
    assert!(keys.up(kc::LEFT_CONTROL).0.is_empty());

    for btn in [button::LEFT, button::SCROLL_UP] {
        assert!(keys.down(kc::LEFT_CONTROL).0.is_empty());
        assert!(keys.down(kc::LEFT_META).0.is_empty());
        assert_eq!(keys.button_down(btn), (vec![], Disposition::PassThrough));
        keys.button_up(btn);
        assert!(keys.up(kc::LEFT_META).0.is_empty());
        assert!(keys.up(kc::LEFT_CONTROL).0.is_empty());
    }

    assert!(keys.down(kc::LEFT_CONTROL).0.is_empty());
    assert!(keys.down(kc::LEFT_META).0.is_empty());
    assert_eq!(keys.scroll(), (vec![], Disposition::PassThrough));
    assert!(keys.up(kc::LEFT_META).0.is_empty());
    assert!(keys.up(kc::LEFT_CONTROL).0.is_empty());

    assert!(keys.down(kc::LEFT_CONTROL).0.is_empty());
    assert!(keys.down(kc::LEFT_META).0.is_empty());
    assert!(keys.matcher.interrupt(keys.now).is_none());
    assert!(keys.up(kc::LEFT_META).0.is_empty());
    assert!(keys.up(kc::LEFT_CONTROL).0.is_empty());

    assert!(keys.down(kc::LEFT_CONTROL).0.is_empty());
    assert!(keys.down(kc::LEFT_META).0.is_empty());
    assert!(keys.matcher.unregister(&id("talk")));
    assert!(keys.matcher.take_pending().is_empty());

    let mut keys = Keys::with(vec![binding.clone()]);
    assert!(keys.down(kc::LEFT_CONTROL).0.is_empty());
    assert!(keys.down(kc::LEFT_META).0.is_empty());
    let pressed_at = keys.now;
    assert!(keys.repeat(kc::LEFT_META).0.is_empty());
    let (events, disposition) = keys.up(kc::LEFT_META);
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
    assert!(keys.up(kc::LEFT_CONTROL).0.is_empty());

    assert!(keys.down(kc::LEFT_META).0.is_empty());
    assert!(keys.down(kc::LEFT_CONTROL).0.is_empty());
    let pressed_at = keys.now;
    let (events, disposition) = keys.up(kc::LEFT_CONTROL);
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
    assert!(keys.up(kc::LEFT_META).0.is_empty());

    let mut keys = Keys::with(vec![lone_toggle("lone", ModifierKey::LeftControl), binding]);
    assert!(keys.down(kc::LEFT_CONTROL).0.is_empty());
    assert!(keys.down(kc::LEFT_META).0.is_empty());
    let (events, _) = keys.up(kc::LEFT_META);
    assert_eq!(
        states(&events),
        vec![
            ("talk".to_owned(), ShortcutState::Pressed),
            ("talk".to_owned(), ShortcutState::Released),
        ]
    );
    assert!(keys.up(kc::LEFT_CONTROL).0.is_empty());
}
