use std::sync::mpsc::channel;
use std::time::Duration;

use dictation_api::HotkeySource;
use dictation_types::{CapturedKey, KeyCaptureEvent, KeyCaptureNotice, KeyCode, ModifierKey};
use platform_macos::keys::{flags, key_code_of, virtual_key, vk};
use platform_macos::{Disposition, InputEvent, InputKind, MacosHotkeySource};

const WAIT: Duration = Duration::from_secs(2);
const QUIET: Duration = Duration::from_millis(80);

#[test]
fn captures_fn_standalone_and_fn_combinations_with_sided_modifiers() {
    let source = MacosHotkeySource::unwatched();
    let (tx, rx) = channel();
    source
        .start_key_capture(Box::new(move |notice| {
            let _ = tx.send(notice);
        }))
        .unwrap();

    assert_eq!(
        source.handle_input(InputEvent::new(
            InputKind::FlagsChanged { key: vk::FUNCTION },
            flags::FN,
            1,
        )),
        Disposition::Swallow
    );
    assert_eq!(
        rx.recv_timeout(WAIT).unwrap(),
        KeyCaptureNotice::Key(KeyCaptureEvent {
            key: CapturedKey::Modifier(ModifierKey::Fn),
            pressed: true,
            held_modifiers: vec![ModifierKey::Fn],
            repeat: false,
        })
    );

    assert_eq!(
        source.handle_input(InputEvent::new(
            InputKind::FlagsChanged { key: vk::FUNCTION },
            0,
            2,
        )),
        Disposition::Swallow
    );
    assert_eq!(
        rx.recv_timeout(WAIT).unwrap(),
        KeyCaptureNotice::Key(KeyCaptureEvent {
            key: CapturedKey::Modifier(ModifierKey::Fn),
            pressed: false,
            held_modifiers: vec![],
            repeat: false,
        })
    );

    source.handle_input(InputEvent::new(
        InputKind::FlagsChanged { key: vk::FUNCTION },
        flags::FN,
        3,
    ));
    assert_eq!(
        rx.recv_timeout(WAIT).unwrap(),
        KeyCaptureNotice::Key(KeyCaptureEvent {
            key: CapturedKey::Modifier(ModifierKey::Fn),
            pressed: true,
            held_modifiers: vec![ModifierKey::Fn],
            repeat: false,
        })
    );

    let left_shift_flags = flags::FN | flags::SHIFT | flags::LEFT_SHIFT;
    assert_eq!(
        source.handle_input(InputEvent::new(
            InputKind::FlagsChanged { key: vk::SHIFT },
            left_shift_flags,
            4,
        )),
        Disposition::PassThrough
    );
    assert_eq!(
        rx.recv_timeout(WAIT).unwrap(),
        KeyCaptureNotice::Key(KeyCaptureEvent {
            key: CapturedKey::Modifier(ModifierKey::LeftShift),
            pressed: true,
            held_modifiers: vec![ModifierKey::Fn, ModifierKey::LeftShift],
            repeat: false,
        })
    );

    source.handle_input(InputEvent::new(
        InputKind::FlagsChanged { key: vk::SHIFT },
        flags::FN,
        5,
    ));
    assert_eq!(
        rx.recv_timeout(WAIT).unwrap(),
        KeyCaptureNotice::Key(KeyCaptureEvent {
            key: CapturedKey::Modifier(ModifierKey::LeftShift),
            pressed: false,
            held_modifiers: vec![ModifierKey::Fn],
            repeat: false,
        })
    );

    assert_eq!(
        source.handle_input(InputEvent::new(
            InputKind::KeyDown {
                key: vk::SPACE,
                repeat: false,
            },
            flags::FN,
            6,
        )),
        Disposition::Swallow
    );
    assert_eq!(
        rx.recv_timeout(WAIT).unwrap(),
        KeyCaptureNotice::Key(KeyCaptureEvent {
            key: CapturedKey::Key(KeyCode::Space),
            pressed: true,
            held_modifiers: vec![ModifierKey::Fn],
            repeat: false,
        })
    );
    assert_eq!(
        source.handle_input(InputEvent::new(
            InputKind::KeyDown {
                key: vk::SPACE,
                repeat: true,
            },
            flags::FN,
            7,
        )),
        Disposition::Swallow
    );
    assert!(rx.recv_timeout(QUIET).is_err());

    assert_eq!(
        source.handle_input(InputEvent::new(
            InputKind::KeyUp { key: vk::SPACE },
            flags::FN,
            8,
        )),
        Disposition::Swallow
    );
    assert_eq!(
        rx.recv_timeout(WAIT).unwrap(),
        KeyCaptureNotice::Key(KeyCaptureEvent {
            key: CapturedKey::Key(KeyCode::Space),
            pressed: false,
            held_modifiers: vec![ModifierKey::Fn],
            repeat: false,
        })
    );

    source.stop_key_capture().unwrap();
}

#[test]
fn captures_right_modifiers_escape_caps_lock_and_ignores_fn_flag_on_f_keys_and_mouse_side_buttons()
{
    let source = MacosHotkeySource::unwatched();
    let (tx, rx) = channel();
    source
        .start_key_capture(Box::new(move |notice| {
            let _ = tx.send(notice);
        }))
        .unwrap();

    source.handle_input(InputEvent::new(
        InputKind::FlagsChanged {
            key: vk::RIGHT_OPTION,
        },
        flags::OPTION | flags::RIGHT_OPTION,
        1,
    ));
    assert_eq!(
        rx.recv_timeout(WAIT).unwrap(),
        KeyCaptureNotice::Key(KeyCaptureEvent {
            key: CapturedKey::Modifier(ModifierKey::RightAlt),
            pressed: true,
            held_modifiers: vec![ModifierKey::RightAlt],
            repeat: false,
        })
    );
    source.handle_input(InputEvent::new(
        InputKind::FlagsChanged {
            key: vk::RIGHT_OPTION,
        },
        0,
        2,
    ));
    assert_eq!(
        rx.recv_timeout(WAIT).unwrap(),
        KeyCaptureNotice::Key(KeyCaptureEvent {
            key: CapturedKey::Modifier(ModifierKey::RightAlt),
            pressed: false,
            held_modifiers: vec![],
            repeat: false,
        })
    );

    let f5 = virtual_key(&KeyCode::Function(5)).unwrap();
    assert_eq!(
        source.handle_input(InputEvent::new(
            InputKind::KeyDown {
                key: f5,
                repeat: false,
            },
            flags::FN,
            3,
        )),
        Disposition::Swallow
    );
    assert_eq!(
        rx.recv_timeout(WAIT).unwrap(),
        KeyCaptureNotice::Key(KeyCaptureEvent {
            key: CapturedKey::Key(KeyCode::Function(5)),
            pressed: true,
            held_modifiers: vec![],
            repeat: false,
        })
    );
    assert_eq!(
        source.handle_input(InputEvent::new(InputKind::KeyUp { key: f5 }, flags::FN, 4)),
        Disposition::Swallow
    );
    let _ = rx.recv_timeout(WAIT).unwrap();

    source.handle_input(InputEvent::new(
        InputKind::FlagsChanged { key: vk::CAPS_LOCK },
        flags::CAPS_LOCK,
        5,
    ));
    assert_eq!(
        rx.recv_timeout(WAIT).unwrap(),
        KeyCaptureNotice::Key(KeyCaptureEvent {
            key: CapturedKey::Modifier(ModifierKey::CapsLock),
            pressed: true,
            held_modifiers: vec![ModifierKey::CapsLock],
            repeat: false,
        })
    );
    assert_eq!(
        rx.recv_timeout(WAIT).unwrap(),
        KeyCaptureNotice::Key(KeyCaptureEvent {
            key: CapturedKey::Modifier(ModifierKey::CapsLock),
            pressed: false,
            held_modifiers: vec![],
            repeat: false,
        })
    );
    source.handle_input(InputEvent::new(
        InputKind::FlagsChanged { key: vk::CAPS_LOCK },
        flags::CAPS_LOCK,
        6,
    ));
    assert!(rx.recv_timeout(QUIET).is_err());

    assert_eq!(
        source.handle_input(InputEvent::new(
            InputKind::KeyDown {
                key: vk::ESCAPE,
                repeat: false,
            },
            0,
            7,
        )),
        Disposition::Swallow
    );
    assert_eq!(
        rx.recv_timeout(WAIT).unwrap(),
        KeyCaptureNotice::Key(KeyCaptureEvent {
            key: CapturedKey::Key(KeyCode::Escape),
            pressed: true,
            held_modifiers: vec![],
            repeat: false,
        })
    );

    for button in [0, 1, 3, 4] {
        assert_eq!(
            source.handle_input(InputEvent::new(InputKind::MouseDown { button }, 0, 8)),
            Disposition::PassThrough
        );
        assert_eq!(
            source.handle_input(InputEvent::new(InputKind::MouseUp { button }, 0, 9)),
            Disposition::PassThrough
        );
    }
    assert!(rx.recv_timeout(QUIET).is_err());

    source.watching_stopped();
    assert_eq!(
        rx.recv_timeout(WAIT).unwrap(),
        KeyCaptureNotice::CaptureStopped
    );
}

#[test]
fn macos_key_code_of_round_trips_every_supported_key() {
    let mut keys = vec![
        KeyCode::Space,
        KeyCode::Escape,
        KeyCode::Return,
        KeyCode::Tab,
    ];
    for ch in "abcdefghijklmnopqrstuvwxyz0123456789-=[]\\;',./`".chars() {
        keys.push(KeyCode::Character(ch));
    }
    for number in 1..=20 {
        keys.push(KeyCode::Function(number));
    }
    for named in [
        "Backspace",
        "Delete",
        "Home",
        "End",
        "PageUp",
        "PageDown",
        "ArrowLeft",
        "ArrowRight",
        "ArrowDown",
        "ArrowUp",
    ] {
        keys.push(KeyCode::Named(named.to_owned()));
    }

    for key in keys {
        let code = virtual_key(&key).unwrap_or_else(|| panic!("missing virtual_key for {key:?}"));
        assert_eq!(
            key_code_of(code),
            Some(key.clone()),
            "round-trip failed for {key:?} (0x{code:02X})"
        );
    }
}
