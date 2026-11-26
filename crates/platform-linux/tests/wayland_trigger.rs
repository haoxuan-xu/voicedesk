//! Validation and XDG Shortcuts Specification formatting checks for Wayland portal triggers.

use dictation_types::{
    ErrorKind, HotkeyBinding, HotkeyTriggerMode, KeyCode, ModifierKey, ShortcutId,
};
use platform_linux::wayland::trigger::{PortalTrigger, xkb_keysym_name};

fn id(name: &str) -> ShortcutId {
    ShortcutId::new(name)
}

fn combo(modifiers: Vec<ModifierKey>, key: KeyCode) -> HotkeyBinding {
    HotkeyBinding::combination(id("talk"), modifiers, key, HotkeyTriggerMode::HoldToTalk)
}

#[test]
fn valid_combinations_format_canonically_per_xdg_shortcuts_spec() {
    let trigger = PortalTrigger::of(&combo(
        vec![ModifierKey::LeftAlt, ModifierKey::RightControl],
        KeyCode::Space,
    ))
    .unwrap();
    assert_eq!(trigger.preferred_trigger(), "CTRL+ALT+space");

    let super_key = PortalTrigger::of(&combo(
        vec![ModifierKey::LeftShift, ModifierKey::RightMeta],
        KeyCode::Character('D'),
    ))
    .unwrap();
    assert_eq!(super_key.preferred_trigger(), "SHIFT+LOGO+d");

    let ctrl_escape =
        PortalTrigger::of(&combo(vec![ModifierKey::LeftControl], KeyCode::Escape)).unwrap();
    assert_eq!(ctrl_escape.preferred_trigger(), "CTRL+Escape");

    let bare_fn_key = PortalTrigger::of(&combo(vec![], KeyCode::Function(9))).unwrap();
    assert_eq!(bare_fn_key.preferred_trigger(), "F9");
}

#[test]
fn unsupported_portal_bindings_are_rejected_with_validation_error() {
    let lone_modifiers = [
        ModifierKey::LeftShift,
        ModifierKey::RightShift,
        ModifierKey::LeftControl,
        ModifierKey::RightControl,
        ModifierKey::LeftAlt,
        ModifierKey::RightAlt,
        ModifierKey::LeftMeta,
        ModifierKey::RightMeta,
        ModifierKey::CapsLock,
        ModifierKey::Fn,
        ModifierKey::MouseSideBack,
        ModifierKey::MouseSideForward,
    ];
    for modifier in lone_modifiers {
        for mode in [
            HotkeyTriggerMode::HoldToTalk,
            HotkeyTriggerMode::ToggleOnPress,
            HotkeyTriggerMode::DoubleTapToggle,
        ] {
            let binding = HotkeyBinding::standalone_modifier(id("lone"), modifier, mode);
            assert_eq!(
                PortalTrigger::of(&binding).unwrap_err().kind,
                ErrorKind::Validation,
                "standalone {modifier:?} ({mode:?}) must be refused"
            );
        }
    }

    for mode in [
        HotkeyTriggerMode::HoldToTalk,
        HotkeyTriggerMode::ToggleOnPress,
    ] {
        let chord = HotkeyBinding::modifier_combination(
            id("chord"),
            vec![ModifierKey::LeftControl, ModifierKey::LeftMeta],
            mode,
        );
        assert_eq!(
            PortalTrigger::of(&chord).unwrap_err().kind,
            ErrorKind::Validation,
            "multi-modifier chord ({mode:?}) must be refused by the portal"
        );
    }

    let bare_escape = HotkeyBinding::combination(
        id("cancel-dictation"),
        vec![],
        KeyCode::Escape,
        HotkeyTriggerMode::ToggleOnPress,
    );
    assert_eq!(
        PortalTrigger::of(&bare_escape).unwrap_err().kind,
        ErrorKind::Validation
    );

    for modifier in [
        ModifierKey::Fn,
        ModifierKey::CapsLock,
        ModifierKey::MouseSideBack,
        ModifierKey::MouseSideForward,
    ] {
        let binding = combo(vec![ModifierKey::LeftControl, modifier], KeyCode::Space);
        assert_eq!(
            PortalTrigger::of(&binding).unwrap_err().kind,
            ErrorKind::Validation,
            "{modifier:?} must be refused in combinations"
        );
    }

    let dup_sides = combo(
        vec![ModifierKey::LeftControl, ModifierKey::RightControl],
        KeyCode::Space,
    );
    assert_eq!(
        PortalTrigger::of(&dup_sides).unwrap_err().kind,
        ErrorKind::Validation
    );

    let non_ascii = combo(vec![ModifierKey::LeftControl], KeyCode::Character('é'));
    assert_eq!(
        PortalTrigger::of(&non_ascii).unwrap_err().kind,
        ErrorKind::Validation
    );
}

#[test]
fn every_supported_key_maps_to_expected_xkb_keysym_name() {
    assert_eq!(xkb_keysym_name(&KeyCode::Space).as_deref(), Some("space"));
    assert_eq!(xkb_keysym_name(&KeyCode::Escape).as_deref(), Some("Escape"));
    assert_eq!(xkb_keysym_name(&KeyCode::Return).as_deref(), Some("Return"));
    assert_eq!(xkb_keysym_name(&KeyCode::Tab).as_deref(), Some("Tab"));

    for n in 1..=24 {
        assert_eq!(
            xkb_keysym_name(&KeyCode::Function(n)).as_deref(),
            Some(format!("F{n}").as_str())
        );
    }
    assert_eq!(xkb_keysym_name(&KeyCode::Function(0)), None);
    assert_eq!(xkb_keysym_name(&KeyCode::Function(25)), None);

    let punctuation = [
        ('-', "minus"),
        ('=', "equal"),
        ('[', "bracketleft"),
        (']', "bracketright"),
        (';', "semicolon"),
        ('\'', "apostrophe"),
        ('`', "grave"),
        ('\\', "backslash"),
        (',', "comma"),
        ('.', "period"),
        ('/', "slash"),
    ];
    for (ch, expected) in punctuation {
        assert_eq!(
            xkb_keysym_name(&KeyCode::Character(ch)).as_deref(),
            Some(expected)
        );
    }

    let named = [
        ("Backspace", "BackSpace"),
        ("Delete", "Delete"),
        ("Insert", "Insert"),
        ("Home", "Home"),
        ("End", "End"),
        ("PageUp", "Page_Up"),
        ("PageDown", "Page_Down"),
        ("ArrowLeft", "Left"),
        ("ArrowRight", "Right"),
        ("ArrowUp", "Up"),
        ("ArrowDown", "Down"),
        ("PrintScreen", "Print"),
        ("ScrollLock", "Scroll_Lock"),
        ("Pause", "Pause"),
        ("ContextMenu", "Menu"),
        ("Help", "Help"),
    ];
    for (key, expected) in named {
        assert_eq!(
            xkb_keysym_name(&KeyCode::Named(key.to_owned())).as_deref(),
            Some(expected)
        );
    }
}
