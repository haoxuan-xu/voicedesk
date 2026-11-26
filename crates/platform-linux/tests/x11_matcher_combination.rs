mod support;

use dictation_types::{HotkeyBinding, HotkeyTriggerMode, KeyCode, ModifierKey, ShortcutState};
use platform_linux::x11::Disposition;
use platform_linux::x11::keys::{kc, keycode_of};
use support::*;

fn control_alt_space() -> Keys {
    Keys::with(vec![combo(
        "talk",
        &[ModifierKey::LeftControl, ModifierKey::LeftAlt],
        KeyCode::Space,
    )])
}

#[test]
fn combination_presses_swallows_and_releases_on_key_up() {
    let mut keys = control_alt_space();
    assert_eq!(
        keys.down(kc::LEFT_CONTROL),
        (vec![], Disposition::PassThrough)
    );
    assert_eq!(keys.down(kc::LEFT_ALT), (vec![], Disposition::PassThrough));
    let (events, disposition) = keys.down(SPACE);
    assert_eq!(states(&events), one("talk", ShortcutState::Pressed));
    assert_eq!(disposition, Disposition::Swallow);
    assert!(keys.matcher.should_swallow_grabbed_key(SPACE));

    let (events, disposition) = keys.up(SPACE);
    assert_eq!(states(&events), one("talk", ShortcutState::Released));
    assert_eq!(disposition, Disposition::Swallow);
    keys.up(kc::LEFT_ALT);
    keys.up(kc::LEFT_CONTROL);
}

#[test]
fn repeats_while_held_are_swallowed_and_emit_nothing() {
    let mut keys = control_alt_space();
    keys.down(kc::LEFT_CONTROL);
    keys.down(kc::LEFT_ALT);
    keys.down(SPACE);
    for _ in 0..3 {
        let (events, disposition) = keys.repeat(SPACE);
        assert!(events.is_empty());
        assert_eq!(disposition, Disposition::Swallow);
    }
}

#[test]
fn releasing_a_modifier_first_releases_while_key_up_stays_swallowed() {
    let mut keys = control_alt_space();
    keys.down(kc::LEFT_CONTROL);
    keys.down(kc::LEFT_ALT);
    keys.down(SPACE);
    let (events, disposition) = keys.up(kc::LEFT_ALT);
    assert_eq!(states(&events), one("talk", ShortcutState::Released));
    assert_eq!(disposition, Disposition::PassThrough);
    assert!(keys.matcher.should_swallow_grabbed_key(SPACE));

    let (events, disposition) = keys.up(SPACE);
    assert!(events.is_empty());
    assert_eq!(disposition, Disposition::Swallow);
}

#[test]
fn left_and_right_modifiers_are_strictly_distinguished_and_wrong_side_replays() {
    let pairs = [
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
    for (modifier, wanted_kc, wrong_kc) in pairs {
        let mut keys = Keys::with(vec![combo("talk", &[modifier], KeyCode::Space)]);
        keys.down(wrong_kc);
        assert!(!keys.matcher.should_swallow_grabbed_key(SPACE));
        let (events, disposition) = keys.down(SPACE);
        assert!(events.is_empty(), "{modifier:?} must ignore opposite side");
        assert_eq!(disposition, Disposition::PassThrough);
        assert!(!keys.matcher.should_swallow_grabbed_key(SPACE));
        keys.up(SPACE);
        keys.up(wrong_kc);

        keys.down(wanted_kc);
        assert!(keys.matcher.should_swallow_grabbed_key(SPACE));
        let (events, disposition) = keys.down(SPACE);
        assert_eq!(states(&events), one("talk", ShortcutState::Pressed));
        assert_eq!(disposition, Disposition::Swallow);
        keys.up(SPACE);
        keys.up(wanted_kc);
    }

    let mut keys = Keys::with(vec![combo(
        "talk",
        &[ModifierKey::LeftControl, ModifierKey::RightShift],
        KeyCode::Space,
    )]);
    keys.down(kc::LEFT_CONTROL);
    keys.down(kc::LEFT_SHIFT);
    assert_eq!(keys.down(SPACE), (vec![], Disposition::PassThrough));
    keys.up(SPACE);
    keys.up(kc::LEFT_SHIFT);
    keys.down(kc::RIGHT_SHIFT);
    let (events, disposition) = keys.down(SPACE);
    assert_eq!(states(&events), one("talk", ShortcutState::Pressed));
    assert_eq!(disposition, Disposition::Swallow);
}

#[test]
fn extra_or_missing_modifiers_do_not_match_and_pass_through() {
    let mut keys = control_alt_space();
    keys.down(kc::LEFT_CONTROL);
    assert_eq!(keys.down(SPACE), (vec![], Disposition::PassThrough));
    keys.up(SPACE);

    keys.down(kc::LEFT_ALT);
    keys.down(kc::LEFT_META);
    assert_eq!(keys.down(SPACE), (vec![], Disposition::PassThrough));
    assert!(!keys.matcher.should_swallow_grabbed_key(SPACE));
}

#[test]
fn lock_keys_toggled_on_never_prevent_combination_matching() {
    let mut keys = control_alt_space();
    for lock_kc in [kc::CAPS_LOCK, kc::NUM_LOCK, kc::SCROLL_LOCK] {
        assert_eq!(keys.down(lock_kc), (vec![], Disposition::PassThrough));
        assert_eq!(keys.up(lock_kc), (vec![], Disposition::PassThrough));
    }
    keys.down(kc::LEFT_CONTROL);
    keys.down(kc::LEFT_ALT);
    let (events, disposition) = keys.down(SPACE);
    assert_eq!(states(&events), one("talk", ShortcutState::Pressed));
    assert_eq!(disposition, Disposition::Swallow);
    let (events, disposition) = keys.up(SPACE);
    assert_eq!(states(&events), one("talk", ShortcutState::Released));
    assert_eq!(disposition, Disposition::Swallow);
}

#[test]
fn another_key_or_modifier_interrupts_a_held_combination() {
    let mut keys = control_alt_space();
    keys.down(kc::LEFT_CONTROL);
    keys.down(kc::LEFT_ALT);
    keys.down(SPACE);

    let (events, disposition) = keys.down(KEY_A);
    assert_eq!(states(&events), one("talk", ShortcutState::Interrupted));
    assert_eq!(disposition, Disposition::PassThrough);
    let (events, disposition) = keys.up(SPACE);
    assert!(events.is_empty(), "no release after an interruption");
    assert_eq!(disposition, Disposition::Swallow);

    let mut keys = control_alt_space();
    keys.down(kc::LEFT_CONTROL);
    keys.down(kc::LEFT_ALT);
    keys.down(SPACE);
    let (events, disposition) = keys.down(kc::LEFT_SHIFT);
    assert_eq!(states(&events), one("talk", ShortcutState::Interrupted));
    assert_eq!(disposition, Disposition::PassThrough);
}

#[test]
fn escape_cancel_and_standalone_function_key_work_and_swallow() {
    let mut keys = Keys::with(vec![
        HotkeyBinding::combination(
            id("cancel-dictation"),
            vec![],
            KeyCode::Escape,
            HotkeyTriggerMode::ToggleOnPress,
        ),
        combo("fn13", &[], KeyCode::Function(13)),
    ]);

    let (events, disposition) = keys.down(kc::ESCAPE);
    assert_eq!(
        states(&events),
        one("cancel-dictation", ShortcutState::Pressed)
    );
    assert_eq!(disposition, Disposition::Swallow);
    let (events, disposition) = keys.up(kc::ESCAPE);
    assert_eq!(
        states(&events),
        one("cancel-dictation", ShortcutState::Released)
    );
    assert_eq!(disposition, Disposition::Swallow);

    let f13 = keycode_of(&KeyCode::Function(13)).unwrap();
    let (events, disposition) = keys.down(f13);
    assert_eq!(states(&events), one("fn13", ShortcutState::Pressed));
    assert_eq!(disposition, Disposition::Swallow);
    let (events, _) = keys.up(f13);
    assert_eq!(states(&events), one("fn13", ShortcutState::Released));
}

#[test]
fn ordinary_keys_always_pass_through() {
    let mut keys = control_alt_space();
    for key in [KEY_A, SPACE, KEY_E] {
        assert_eq!(keys.down(key), (vec![], Disposition::PassThrough));
        assert_eq!(keys.repeat(key), (vec![], Disposition::PassThrough));
        assert_eq!(keys.up(key), (vec![], Disposition::PassThrough));
    }
}
