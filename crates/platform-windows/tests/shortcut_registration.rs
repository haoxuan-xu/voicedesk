mod support;

use std::collections::BTreeSet;

use dictation_types::{
    ErrorKind, HotkeyBinding, HotkeyTriggerMode, KeyCode, ModifierKey, ShortcutState,
};
use platform_windows::keys::{self, vk};
use platform_windows::{Disposition, ShortcutMatcher};
use support::*;

fn refused(binding: HotkeyBinding) -> ErrorKind {
    ShortcutMatcher::new()
        .register(binding)
        .expect_err("must be refused")
        .kind
}

#[test]
fn fn_is_refused_alone_and_in_combinations() {
    for mode in [
        HotkeyTriggerMode::HoldToTalk,
        HotkeyTriggerMode::ToggleOnPress,
        HotkeyTriggerMode::DoubleTapToggle,
    ] {
        let binding = HotkeyBinding::standalone_modifier(id("talk"), ModifierKey::Fn, mode);
        assert_eq!(refused(binding), ErrorKind::Validation, "{mode:?}");
    }
    assert_eq!(
        refused(combo("talk", &[ModifierKey::Fn], KeyCode::Space)),
        ErrorKind::Validation
    );
    assert_eq!(
        refused(combo(
            "talk",
            &[ModifierKey::LeftControl, ModifierKey::Fn],
            KeyCode::Space
        )),
        ErrorKind::Validation
    );
    assert_eq!(
        refused(chord("talk", &[ModifierKey::LeftControl, ModifierKey::Fn])),
        ErrorKind::Validation
    );
}

#[test]
fn caps_lock_cannot_be_held_but_supports_toggle_and_double_tap() {
    assert_eq!(
        refused(lone("talk", ModifierKey::CapsLock)),
        ErrorKind::Validation
    );
    let mut matcher = ShortcutMatcher::new();
    matcher
        .register(lone_toggle("talk", ModifierKey::CapsLock))
        .unwrap();
    matcher
        .register(lone_double_tap("talk", ModifierKey::CapsLock))
        .unwrap();
}

#[test]
fn caps_lock_and_mouse_buttons_work_only_on_their_own() {
    for modifier in [
        ModifierKey::CapsLock,
        ModifierKey::MouseSideBack,
        ModifierKey::MouseSideForward,
    ] {
        let binding = combo(
            "talk",
            &[ModifierKey::LeftControl, modifier],
            KeyCode::Space,
        );
        assert_eq!(refused(binding), ErrorKind::Validation, "{modifier:?}");

        let chord_binding = chord("talk", &[ModifierKey::LeftControl, modifier]);
        assert_eq!(
            refused(chord_binding),
            ErrorKind::Validation,
            "modifier-only {modifier:?}"
        );
    }
}

#[test]
fn double_tap_on_a_mouse_side_button_is_refused() {
    for button in [ModifierKey::MouseSideBack, ModifierKey::MouseSideForward] {
        assert_eq!(
            refused(lone_double_tap("talk", button)),
            ErrorKind::Validation,
            "{button:?}"
        );
    }
    let mut matcher = ShortcutMatcher::new();
    matcher
        .register(lone_double_tap("talk", ModifierKey::RightAlt))
        .unwrap();
    matcher
        .register(lone_double_tap("win", ModifierKey::LeftMeta))
        .unwrap();
}

#[test]
fn unsupported_and_invalid_keys_are_refused() {
    let control = &[ModifierKey::LeftControl];
    for key in [
        KeyCode::Function(0),
        KeyCode::Function(25),
        KeyCode::Character('é'),
        KeyCode::Character('ß'),
        KeyCode::Named("arrowup".to_owned()),
        KeyCode::Named("VolumeUp".to_owned()),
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
fn every_character_function_and_known_named_key_maps_uniquely() {
    let characters = r"abcdefghijklmnopqrstuvwxyz0123456789-=[]\;',./`";
    let mut seen = BTreeSet::new();
    for ch in characters.chars() {
        let code = keys::virtual_key(&KeyCode::Character(ch))
            .unwrap_or_else(|| panic!("{ch} must have a virtual key"));
        assert!(seen.insert(code), "{ch} shares a virtual key");
    }
    assert_eq!(
        keys::virtual_key(&KeyCode::Character('A')),
        keys::virtual_key(&KeyCode::Character('a'))
    );

    for number in 1..=24 {
        let code = keys::virtual_key(&KeyCode::Function(number))
            .unwrap_or_else(|| panic!("F{number} must have a virtual key"));
        assert!(seen.insert(code), "F{number} shares a virtual key");
    }

    let named = [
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
    ];
    for name in named {
        let code = keys::virtual_key(&KeyCode::Named(name.to_owned()))
            .unwrap_or_else(|| panic!("{name} must have a virtual key"));
        assert!(seen.insert(code), "{name} shares a virtual key");
        ShortcutMatcher::new()
            .register(combo(
                "talk",
                &[ModifierKey::LeftControl],
                KeyCode::Named(name.to_owned()),
            ))
            .unwrap();
    }
}

#[test]
fn two_shortcuts_on_the_same_keys_are_refused() {
    let mut matcher = ShortcutMatcher::new();
    matcher
        .register(lone("first", ModifierKey::RightAlt))
        .unwrap();
    let err = matcher
        .register(lone("second", ModifierKey::RightAlt))
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::AlreadyExists);
    assert!(err.message.contains("first"));

    let err = matcher
        .register(lone_toggle("toggle", ModifierKey::RightAlt))
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::AlreadyExists);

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
        .register(lone("subset", ModifierKey::LeftControl))
        .unwrap();
}

#[test]
fn registering_the_same_id_again_replaces_it_and_failed_replacement_keeps_old() {
    let mut matcher = ShortcutMatcher::new();
    matcher
        .register(lone("talk", ModifierKey::RightAlt))
        .unwrap();
    matcher
        .register(lone_toggle("talk", ModifierKey::LeftControl))
        .unwrap();
    let bindings = matcher.bindings();
    assert_eq!(bindings.len(), 1);
    assert_eq!(bindings[0].modifiers, [ModifierKey::LeftControl]);
    assert_eq!(bindings[0].trigger_mode, HotkeyTriggerMode::ToggleOnPress);

    matcher.register(lone("talk", ModifierKey::Fn)).unwrap_err();
    assert_eq!(matcher.bindings()[0].modifiers, [ModifierKey::LeftControl]);
}

#[test]
fn unregistering_and_clearing_interrupt_an_active_press_and_keep_swallowed_release() {
    let mut keys = Keys::with(vec![lone("talk", ModifierKey::RightAlt)]);
    keys.key_down(vk::RIGHT_ALT);
    assert!(keys.matcher.unregister(&id("talk")));
    assert!(!keys.matcher.unregister(&id("talk")));
    assert_eq!(
        states(&keys.matcher.take_pending()),
        one("talk", ShortcutState::Interrupted)
    );
    let (events, _) = keys.key_up(vk::RIGHT_ALT);
    assert!(events.is_empty());

    let mut keys = Keys::with(vec![combo(
        "talk",
        &[ModifierKey::LeftControl],
        KeyCode::Space,
    )]);
    keys.key_down(vk::LEFT_CONTROL);
    keys.key_down(SPACE);
    keys.matcher.clear();
    assert!(keys.matcher.bindings().is_empty());
    assert_eq!(
        states(&keys.matcher.take_pending()),
        one("talk", ShortcutState::Interrupted)
    );
    let (events, action) = keys.key_up(SPACE);
    assert!(events.is_empty());
    assert_eq!(action.disposition, Disposition::Swallow);
}
