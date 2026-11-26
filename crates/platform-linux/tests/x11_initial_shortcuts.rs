mod support;

use dictation_types::{HotkeyBinding, HotkeyTriggerMode, KeyCode, ModifierKey, ShortcutState};
use platform_linux::x11::Disposition;
use platform_linux::x11::keys::kc;
use support::*;

fn x11_dictate() -> HotkeyBinding {
    lone_toggle("dictate", ModifierKey::RightControl)
}

fn x11_translate() -> HotkeyBinding {
    chord_toggle(
        "translate",
        &[ModifierKey::RightControl, ModifierKey::RightShift],
    )
}

fn x11_ask() -> HotkeyBinding {
    HotkeyBinding::combination(
        id("ask"),
        vec![ModifierKey::RightControl],
        KeyCode::Space,
        HotkeyTriggerMode::ToggleOnPress,
    )
}

#[test]
fn x11_initial_three_shortcuts_register_and_trigger_without_conflict() {
    let mut keys = Keys::with(vec![x11_dictate(), x11_translate(), x11_ask()]);
    assert_eq!(keys.matcher.bindings().len(), 3);

    assert_eq!(
        keys.down(kc::RIGHT_CONTROL),
        (vec![], Disposition::PassThrough)
    );
    let (events, disposition) = keys.up(kc::RIGHT_CONTROL);
    assert_eq!(disposition, Disposition::PassThrough);
    assert_eq!(
        states(&events),
        vec![
            ("dictate".to_owned(), ShortcutState::Pressed),
            ("dictate".to_owned(), ShortcutState::Released),
        ]
    );

    assert_eq!(
        keys.down(kc::RIGHT_CONTROL),
        (vec![], Disposition::PassThrough)
    );
    assert_eq!(
        keys.down(kc::RIGHT_SHIFT),
        (vec![], Disposition::PassThrough)
    );
    let (events, disposition) = keys.up(kc::RIGHT_SHIFT);
    assert_eq!(disposition, Disposition::PassThrough);
    assert_eq!(
        states(&events),
        vec![
            ("translate".to_owned(), ShortcutState::Pressed),
            ("translate".to_owned(), ShortcutState::Released),
        ]
    );
    assert_eq!(
        keys.up(kc::RIGHT_CONTROL),
        (vec![], Disposition::PassThrough)
    );

    assert_eq!(
        keys.down(kc::RIGHT_CONTROL),
        (vec![], Disposition::PassThrough)
    );
    assert_eq!(
        keys.down(kc::RIGHT_SHIFT),
        (vec![], Disposition::PassThrough)
    );
    let (events, disposition) = keys.up(kc::RIGHT_CONTROL);
    assert_eq!(disposition, Disposition::PassThrough);
    assert_eq!(
        states(&events),
        vec![
            ("translate".to_owned(), ShortcutState::Pressed),
            ("translate".to_owned(), ShortcutState::Released),
        ]
    );
    assert_eq!(keys.up(kc::RIGHT_SHIFT), (vec![], Disposition::PassThrough));

    assert_eq!(
        keys.down(kc::RIGHT_SHIFT),
        (vec![], Disposition::PassThrough)
    );
    assert_eq!(
        keys.down(kc::RIGHT_CONTROL),
        (vec![], Disposition::PassThrough)
    );
    let (events, _) = keys.up(kc::RIGHT_CONTROL);
    assert_eq!(
        states(&events),
        vec![
            ("translate".to_owned(), ShortcutState::Pressed),
            ("translate".to_owned(), ShortcutState::Released),
        ]
    );
    assert_eq!(keys.up(kc::RIGHT_SHIFT), (vec![], Disposition::PassThrough));

    assert_eq!(
        keys.down(kc::RIGHT_CONTROL),
        (vec![], Disposition::PassThrough)
    );
    let (events, disposition) = keys.down(SPACE);
    assert_eq!(disposition, Disposition::Swallow);
    assert_eq!(states(&events), one("ask", ShortcutState::Pressed));
    let (events, disposition) = keys.up(SPACE);
    assert_eq!(disposition, Disposition::Swallow);
    assert_eq!(states(&events), one("ask", ShortcutState::Released));
    assert_eq!(
        keys.up(kc::RIGHT_CONTROL),
        (vec![], Disposition::PassThrough)
    );

    assert_eq!(
        keys.down(kc::RIGHT_CONTROL),
        (vec![], Disposition::PassThrough)
    );
    assert_eq!(keys.down(KEY_A), (vec![], Disposition::PassThrough));
    assert_eq!(keys.up(KEY_A), (vec![], Disposition::PassThrough));
    assert_eq!(
        keys.up(kc::RIGHT_CONTROL),
        (vec![], Disposition::PassThrough)
    );
}

#[test]
fn x11_unregistered_ask_passes_space_through_without_misfiring_dictate_or_translate() {
    let mut keys = Keys::with(vec![x11_dictate(), x11_translate()]);
    assert_eq!(keys.matcher.bindings().len(), 2);

    assert_eq!(
        keys.down(kc::RIGHT_CONTROL),
        (vec![], Disposition::PassThrough)
    );
    assert_eq!(keys.down(SPACE), (vec![], Disposition::PassThrough));
    assert_eq!(keys.up(SPACE), (vec![], Disposition::PassThrough));
    assert_eq!(
        keys.up(kc::RIGHT_CONTROL),
        (vec![], Disposition::PassThrough)
    );

    assert_eq!(
        keys.down(kc::RIGHT_CONTROL),
        (vec![], Disposition::PassThrough)
    );
    assert_eq!(
        keys.down(kc::RIGHT_SHIFT),
        (vec![], Disposition::PassThrough)
    );
    let (events, _) = keys.up(kc::RIGHT_SHIFT);
    assert_eq!(
        states(&events),
        vec![
            ("translate".to_owned(), ShortcutState::Pressed),
            ("translate".to_owned(), ShortcutState::Released),
        ]
    );
    assert_eq!(
        keys.up(kc::RIGHT_CONTROL),
        (vec![], Disposition::PassThrough)
    );
}
