mod support;

use std::sync::mpsc::channel;
use std::time::Duration;

use dictation_api::HotkeySource;
use dictation_types::{
    HotkeyBinding, HotkeyNotice, HotkeyTriggerMode, KeyCode, ModifierKey, ShortcutId, ShortcutState,
};
use platform_macos::keys::{flags, vk};
use platform_macos::{Disposition, InputEvent, InputKind, MacosHotkeySource};
use support::*;

const RIGHT_SHIFT: u64 = flags::SHIFT | flags::RIGHT_SHIFT;

fn macos_dictate() -> HotkeyBinding {
    lone_toggle("dictate", ModifierKey::Fn)
}

fn macos_translate() -> HotkeyBinding {
    chord_toggle("translate", &[ModifierKey::Fn, ModifierKey::LeftShift])
}

fn macos_ask() -> HotkeyBinding {
    HotkeyBinding::combination(
        ShortcutId::new("ask"),
        vec![ModifierKey::Fn],
        KeyCode::Space,
        HotkeyTriggerMode::ToggleOnPress,
    )
}

#[test]
fn macos_initial_three_shortcuts_register_and_trigger_without_conflict() {
    let mut keys = Keys::with(vec![macos_dictate(), macos_translate(), macos_ask()]);
    assert_eq!(keys.matcher.bindings().len(), 3);

    let (events, disposition) = keys.modifier(vk::FUNCTION, flags::FN);
    assert!(events.is_empty());
    assert_eq!(disposition, Disposition::Swallow);
    let (events, disposition) = keys.modifier(vk::FUNCTION, 0);
    assert_eq!(disposition, Disposition::Swallow);
    assert_eq!(
        states(&events),
        vec![
            ("dictate".to_owned(), ShortcutState::Pressed),
            ("dictate".to_owned(), ShortcutState::Released),
        ]
    );

    assert!(keys.modifier(vk::FUNCTION, flags::FN).0.is_empty());
    assert!(
        keys.modifier(vk::SHIFT, flags::FN | LEFT_SHIFT)
            .0
            .is_empty()
    );
    let (events, disposition) = keys.modifier(vk::SHIFT, flags::FN);
    assert_eq!(disposition, Disposition::PassThrough);
    assert_eq!(
        states(&events),
        vec![
            ("translate".to_owned(), ShortcutState::Pressed),
            ("translate".to_owned(), ShortcutState::Released),
        ]
    );
    assert!(keys.modifier(vk::FUNCTION, 0).0.is_empty());

    assert!(keys.modifier(vk::FUNCTION, flags::FN).0.is_empty());
    assert!(
        keys.modifier(vk::SHIFT, flags::FN | LEFT_SHIFT)
            .0
            .is_empty()
    );
    let (events, _) = keys.modifier(vk::FUNCTION, LEFT_SHIFT);
    assert_eq!(
        states(&events),
        vec![
            ("translate".to_owned(), ShortcutState::Pressed),
            ("translate".to_owned(), ShortcutState::Released),
        ]
    );
    assert!(keys.modifier(vk::SHIFT, 0).0.is_empty());

    assert!(keys.modifier(vk::SHIFT, LEFT_SHIFT).0.is_empty());
    assert!(
        keys.modifier(vk::FUNCTION, LEFT_SHIFT | flags::FN)
            .0
            .is_empty()
    );
    let (events, _) = keys.modifier(vk::FUNCTION, LEFT_SHIFT);
    assert_eq!(
        states(&events),
        vec![
            ("translate".to_owned(), ShortcutState::Pressed),
            ("translate".to_owned(), ShortcutState::Released),
        ]
    );
    assert!(keys.modifier(vk::SHIFT, 0).0.is_empty());

    assert!(keys.modifier(vk::FUNCTION, flags::FN).0.is_empty());
    assert!(
        keys.modifier(vk::RIGHT_SHIFT, flags::FN | RIGHT_SHIFT)
            .0
            .is_empty()
    );
    assert!(keys.modifier(vk::RIGHT_SHIFT, flags::FN).0.is_empty());
    assert!(keys.modifier(vk::FUNCTION, 0).0.is_empty());

    assert!(keys.modifier(vk::FUNCTION, flags::FN).0.is_empty());
    let (events, disposition) = keys.down(SPACE, flags::FN);
    assert_eq!(disposition, Disposition::Swallow);
    assert_eq!(states(&events), one("ask", ShortcutState::Pressed));
    let (events, disposition) = keys.up(SPACE, flags::FN);
    assert_eq!(disposition, Disposition::Swallow);
    assert_eq!(states(&events), one("ask", ShortcutState::Released));
    assert!(keys.modifier(vk::FUNCTION, 0).0.is_empty());

    assert!(keys.modifier(vk::FUNCTION, flags::FN).0.is_empty());
    assert!(
        keys.modifier(vk::SHIFT, flags::FN | LEFT_SHIFT)
            .0
            .is_empty()
    );
    let (events, disposition) = keys.down(KEY_A, flags::FN | LEFT_SHIFT);
    assert!(events.is_empty());
    assert_eq!(disposition, Disposition::PassThrough);
    assert_eq!(
        keys.up(KEY_A, flags::FN | LEFT_SHIFT),
        (vec![], Disposition::PassThrough)
    );
    assert!(keys.modifier(vk::SHIFT, flags::FN).0.is_empty());
    assert!(keys.modifier(vk::FUNCTION, 0).0.is_empty());
}

#[test]
fn unregistered_ask_key_passes_space_through_and_never_misfires_dictate_or_translate() {
    let source = MacosHotkeySource::unwatched();
    source.register(macos_dictate()).unwrap();
    source.register(macos_translate()).unwrap();
    assert_eq!(
        source.list_bindings().unwrap(),
        vec![macos_dictate(), macos_translate()]
    );

    let (tx, rx) = channel();
    source
        .listen(Box::new(move |notice| {
            let _ = tx.send(notice);
        }))
        .unwrap();

    assert_eq!(
        source.handle_input(InputEvent::new(
            InputKind::FlagsChanged { key: vk::FUNCTION },
            flags::FN,
            10,
        )),
        Disposition::Swallow
    );
    assert_eq!(
        source.handle_input(InputEvent::new(
            InputKind::KeyDown {
                key: SPACE,
                repeat: false,
            },
            flags::FN,
            20,
        )),
        Disposition::PassThrough
    );
    assert_eq!(
        source.handle_input(InputEvent::new(
            InputKind::KeyUp { key: SPACE },
            flags::FN,
            30,
        )),
        Disposition::PassThrough
    );
    assert_eq!(
        source.handle_input(InputEvent::new(
            InputKind::FlagsChanged { key: vk::FUNCTION },
            0,
            40,
        )),
        Disposition::Swallow
    );

    source.handle_input(InputEvent::new(
        InputKind::FlagsChanged { key: vk::FUNCTION },
        flags::FN,
        50,
    ));
    source.handle_input(InputEvent::new(
        InputKind::FlagsChanged { key: vk::SHIFT },
        flags::FN | LEFT_SHIFT,
        60,
    ));
    source.handle_input(InputEvent::new(
        InputKind::FlagsChanged { key: vk::SHIFT },
        flags::FN,
        70,
    ));
    source.handle_input(InputEvent::new(
        InputKind::FlagsChanged { key: vk::FUNCTION },
        0,
        80,
    ));

    let first = rx
        .recv_timeout(Duration::from_secs(2))
        .expect("translate Pressed");
    let second = rx
        .recv_timeout(Duration::from_secs(2))
        .expect("translate Released");
    assert_eq!(
        first,
        HotkeyNotice::Shortcut(dictation_types::ShortcutEvent {
            binding_id: ShortcutId::new("translate"),
            state: ShortcutState::Pressed,
            timestamp_ms: 60,
        })
    );
    assert_eq!(
        second,
        HotkeyNotice::Shortcut(dictation_types::ShortcutEvent {
            binding_id: ShortcutId::new("translate"),
            state: ShortcutState::Released,
            timestamp_ms: 70,
        })
    );
    assert!(rx.try_recv().is_err());
    source.stop_listening().unwrap();
}
