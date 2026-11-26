mod support;

use std::collections::BTreeSet;

use dictation_types::{
    ErrorKind, HotkeyBinding, HotkeyTriggerMode, KeyCode, ModifierKey, ShortcutState,
};
use platform_linux::x11::keys::{kc, keycode_of};
use platform_linux::x11::{Disposition, ShortcutMatcher};
use support::*;

fn refused(binding: HotkeyBinding) -> ErrorKind {
    ShortcutMatcher::new()
        .register(binding)
        .expect_err("must be refused")
        .kind
}

#[test]
fn fn_is_rejected_alone_and_in_combinations() {
    for mode in [
        HotkeyTriggerMode::HoldToTalk,
        HotkeyTriggerMode::ToggleOnPress,
        HotkeyTriggerMode::DoubleTapToggle,
    ] {
        let binding = HotkeyBinding::standalone_modifier(id("talk"), ModifierKey::Fn, mode);
        let err = ShortcutMatcher::new()
            .register(binding)
            .expect_err("Fn must be rejected on Linux X11");
        assert_eq!(err.kind, ErrorKind::Validation);
        assert!(err.message.contains("Fn"), "{err}");
    }
    for modifiers in [
        vec![ModifierKey::Fn],
        vec![ModifierKey::LeftControl, ModifierKey::Fn],
        vec![ModifierKey::Fn, ModifierKey::RightAlt],
    ] {
        let err = ShortcutMatcher::new()
            .register(combo("talk", &modifiers, KeyCode::Space))
            .expect_err("Fn combination must be rejected on Linux X11");
        assert_eq!(err.kind, ErrorKind::Validation);
    }
    assert_eq!(
        refused(chord("talk", &[ModifierKey::LeftControl, ModifierKey::Fn])),
        ErrorKind::Validation
    );
}

#[test]
fn caps_lock_refuses_hold_to_talk_and_combinations_but_allows_toggle_and_double_tap() {
    let err = ShortcutMatcher::new()
        .register(lone("hold", ModifierKey::CapsLock))
        .expect_err("Caps Lock hold-to-talk must be refused");
    assert_eq!(err.kind, ErrorKind::Validation);
    assert!(err.message.contains("Caps Lock"), "{err}");

    for binding in [
        lone_toggle("toggle", ModifierKey::CapsLock),
        lone_double_tap("double", ModifierKey::CapsLock),
    ] {
        ShortcutMatcher::new().register(binding).unwrap();
    }
    assert_eq!(
        refused(combo(
            "talk",
            &[ModifierKey::LeftControl, ModifierKey::CapsLock],
            KeyCode::Space,
        )),
        ErrorKind::Validation
    );
    assert_eq!(
        refused(chord(
            "talk",
            &[ModifierKey::LeftControl, ModifierKey::CapsLock],
        )),
        ErrorKind::Validation
    );
}

#[test]
fn mouse_side_buttons_reject_combinations_and_double_tap() {
    for button in [ModifierKey::MouseSideBack, ModifierKey::MouseSideForward] {
        assert_eq!(
            refused(combo(
                "talk",
                &[ModifierKey::LeftControl, button],
                KeyCode::Space,
            )),
            ErrorKind::Validation
        );
        assert_eq!(
            refused(chord("talk", &[ModifierKey::LeftControl, button])),
            ErrorKind::Validation
        );
        assert_eq!(
            refused(lone_double_tap("talk", button)),
            ErrorKind::Validation
        );
        ShortcutMatcher::new()
            .register(lone("hold", button))
            .unwrap();
        ShortcutMatcher::new()
            .register(lone_toggle("toggle", button))
            .unwrap();
    }
}

#[test]
fn keys_without_a_physical_us_evdev_keycode_are_refused() {
    let control = &[ModifierKey::LeftControl];
    for key in [
        KeyCode::Function(0),
        KeyCode::Function(25),
        KeyCode::Character('é'),
        KeyCode::Character('ß'),
        KeyCode::Named("arrowup".to_owned()),
    ] {
        assert_eq!(
            refused(combo("talk", control, key.clone())),
            ErrorKind::Validation,
            "{key:?}"
        );
    }
    assert_eq!(
        refused(combo("talk", &[], KeyCode::Character('a'))),
        ErrorKind::Validation
    );
}

#[test]
fn two_shortcuts_on_the_same_keys_are_refused_but_different_sides_are_distinct() {
    let mut matcher = ShortcutMatcher::new();
    matcher
        .register(lone("first", ModifierKey::RightAlt))
        .unwrap();
    let err = matcher
        .register(lone("second", ModifierKey::RightAlt))
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::AlreadyExists);
    assert!(err.message.contains("first"));

    matcher
        .register(lone("left", ModifierKey::LeftAlt))
        .unwrap();

    matcher
        .register(combo(
            "a",
            &[ModifierKey::LeftControl, ModifierKey::LeftAlt],
            KeyCode::Space,
        ))
        .unwrap();
    let err = matcher
        .register(combo(
            "b",
            &[ModifierKey::LeftAlt, ModifierKey::LeftControl],
            KeyCode::Space,
        ))
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::AlreadyExists);

    matcher
        .register(combo(
            "c",
            &[ModifierKey::RightControl, ModifierKey::LeftAlt],
            KeyCode::Space,
        ))
        .unwrap();

    matcher
        .register(chord(
            "chord-a",
            &[ModifierKey::LeftControl, ModifierKey::LeftMeta],
        ))
        .unwrap();
    let err = matcher
        .register(chord_toggle(
            "chord-b",
            &[ModifierKey::LeftMeta, ModifierKey::LeftControl],
        ))
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::AlreadyExists);
    matcher
        .register(chord(
            "chord-right",
            &[ModifierKey::RightControl, ModifierKey::LeftMeta],
        ))
        .unwrap();
    matcher
        .register(lone("subset", ModifierKey::LeftControl))
        .unwrap();
}

#[test]
fn replacing_and_unregistering_behave_per_contract() {
    let mut matcher = ShortcutMatcher::new();
    matcher
        .register(lone("talk", ModifierKey::RightAlt))
        .unwrap();
    matcher.register(lone("talk", ModifierKey::Fn)).unwrap_err();
    matcher
        .register(lone("talk", ModifierKey::CapsLock))
        .unwrap_err();
    assert_eq!(matcher.bindings()[0].modifiers, [ModifierKey::RightAlt]);

    matcher
        .register(lone_toggle("talk", ModifierKey::LeftMeta))
        .unwrap();
    assert_eq!(matcher.bindings().len(), 1);
    assert_eq!(matcher.bindings()[0].modifiers, [ModifierKey::LeftMeta]);
    assert_eq!(
        matcher.bindings()[0].trigger_mode,
        HotkeyTriggerMode::ToggleOnPress
    );
}

#[test]
fn unregistering_or_clearing_an_active_press_interrupts_it() {
    let mut keys = Keys::with(vec![lone("talk", ModifierKey::RightAlt)]);
    keys.down(kc::RIGHT_ALT);
    assert!(keys.matcher.unregister(&id("talk")));
    assert!(!keys.matcher.unregister(&id("talk")));
    assert_eq!(
        states(&keys.matcher.take_pending()),
        one("talk", ShortcutState::Interrupted)
    );
    assert_eq!(keys.up(kc::RIGHT_ALT), (vec![], Disposition::PassThrough));

    let mut keys = Keys::with(vec![combo(
        "talk",
        &[ModifierKey::LeftControl],
        KeyCode::Space,
    )]);
    keys.down(kc::LEFT_CONTROL);
    keys.down(SPACE);
    keys.matcher.clear();
    assert_eq!(
        states(&keys.matcher.take_pending()),
        one("talk", ShortcutState::Interrupted)
    );
    assert_eq!(keys.up(SPACE), (vec![], Disposition::Swallow));
}

#[test]
fn every_us_character_function_and_known_named_key_maps_uniquely() {
    let characters = r"abcdefghijklmnopqrstuvwxyz0123456789-=[]\;',./`";
    let mut seen = BTreeSet::new();
    for ch in characters.chars() {
        let code = keycode_of(&KeyCode::Character(ch))
            .unwrap_or_else(|| panic!("missing keycode for {ch}"));
        assert!(seen.insert(code), "duplicate keycode for {ch}");
    }
    assert_eq!(
        keycode_of(&KeyCode::Character('A')),
        keycode_of(&KeyCode::Character('a'))
    );
    for n in 1..=24u8 {
        let code =
            keycode_of(&KeyCode::Function(n)).unwrap_or_else(|| panic!("missing keycode for F{n}"));
        assert!(seen.insert(code), "duplicate keycode for F{n}");
    }
    for name in [
        "Backspace",
        "Delete",
        "Insert",
        "Home",
        "End",
        "PageUp",
        "PageDown",
        "ArrowLeft",
        "ArrowRight",
        "ArrowUp",
        "ArrowDown",
        "PrintScreen",
        "ScrollLock",
        "Pause",
        "ContextMenu",
        "Help",
    ] {
        let code = keycode_of(&KeyCode::Named(name.to_owned()))
            .unwrap_or_else(|| panic!("missing keycode for {name}"));
        assert!(seen.insert(code), "duplicate keycode for {name}");
    }
}
