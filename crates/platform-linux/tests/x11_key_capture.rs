use std::sync::mpsc::channel;
use std::time::Duration;

use dictation_api::HotkeySource;
use dictation_types::{
    CapturedKey, ErrorKind, KeyCaptureEvent, KeyCaptureNotice, KeyCode, ModifierKey,
};
use platform_linux::wayland::WaylandHotkeySource;
use platform_linux::x11::keys::{button, kc, key_code_of, keycode_of};
use platform_linux::x11::{Disposition, InputEvent, InputKind, X11HotkeySource};

const WAIT: Duration = Duration::from_secs(2);
const QUIET: Duration = Duration::from_millis(80);

#[test]
fn x11_captures_sided_modifiers_chords_escape_ignores_mouse_side_buttons_and_reports_stop() {
    let source = X11HotkeySource::unwatched();
    let (tx, rx) = channel();
    source
        .start_key_capture(Box::new(move |notice| {
            let _ = tx.send(notice);
        }))
        .unwrap();

    assert_eq!(
        source.handle_input(InputEvent::new(
            InputKind::KeyDown {
                keycode: kc::RIGHT_CONTROL,
                repeat: false,
            },
            1,
        )),
        Disposition::PassThrough
    );
    assert_eq!(
        rx.recv_timeout(WAIT).unwrap(),
        KeyCaptureNotice::Key(KeyCaptureEvent {
            key: CapturedKey::Modifier(ModifierKey::RightControl),
            pressed: true,
            held_modifiers: vec![ModifierKey::RightControl],
            repeat: false,
        })
    );
    source.handle_input(InputEvent::new(
        InputKind::KeyDown {
            keycode: kc::RIGHT_CONTROL,
            repeat: true,
        },
        2,
    ));
    assert!(rx.recv_timeout(QUIET).is_err());

    source.handle_input(InputEvent::new(
        InputKind::KeyDown {
            keycode: kc::RIGHT_SHIFT,
            repeat: false,
        },
        3,
    ));
    assert_eq!(
        rx.recv_timeout(WAIT).unwrap(),
        KeyCaptureNotice::Key(KeyCaptureEvent {
            key: CapturedKey::Modifier(ModifierKey::RightShift),
            pressed: true,
            held_modifiers: vec![ModifierKey::RightShift, ModifierKey::RightControl],
            repeat: false,
        })
    );

    let key_a = keycode_of(&KeyCode::Character('a')).unwrap();
    source.handle_input(InputEvent::new(
        InputKind::KeyDown {
            keycode: key_a,
            repeat: false,
        },
        4,
    ));
    assert_eq!(
        rx.recv_timeout(WAIT).unwrap(),
        KeyCaptureNotice::Key(KeyCaptureEvent {
            key: CapturedKey::Key(KeyCode::Character('a')),
            pressed: true,
            held_modifiers: vec![ModifierKey::RightShift, ModifierKey::RightControl],
            repeat: false,
        })
    );

    source.handle_input(InputEvent::new(
        InputKind::KeyUp {
            keycode: kc::RIGHT_SHIFT,
        },
        5,
    ));
    let _ = rx.recv_timeout(WAIT).unwrap();
    source.handle_input(InputEvent::new(
        InputKind::KeyUp {
            keycode: kc::RIGHT_CONTROL,
        },
        6,
    ));
    let _ = rx.recv_timeout(WAIT).unwrap();

    source.handle_input(InputEvent::new(
        InputKind::KeyDown {
            keycode: kc::ESCAPE,
            repeat: false,
        },
        7,
    ));
    assert_eq!(
        rx.recv_timeout(WAIT).unwrap(),
        KeyCaptureNotice::Key(KeyCaptureEvent {
            key: CapturedKey::Key(KeyCode::Escape),
            pressed: true,
            held_modifiers: vec![],
            repeat: false,
        })
    );

    for btn in [
        button::LEFT,
        button::RIGHT,
        button::SIDE_BACK,
        button::SIDE_FORWARD,
    ] {
        assert_eq!(
            source.handle_input(InputEvent::new(InputKind::ButtonDown { button: btn }, 8)),
            Disposition::PassThrough
        );
        assert_eq!(
            source.handle_input(InputEvent::new(InputKind::ButtonUp { button: btn }, 9)),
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
fn wayland_portal_reports_unsupported_for_raw_key_capture() {
    let source = WaylandHotkeySource::unwatched();
    let err = source
        .start_key_capture(Box::new(|_| {}))
        .expect_err("Wayland portal cannot capture arbitrary raw keys globally");
    assert_eq!(err.kind, ErrorKind::Unsupported);
}

#[test]
fn x11_key_code_of_round_trips_every_supported_key() {
    let mut keys = vec![
        KeyCode::Space,
        KeyCode::Escape,
        KeyCode::Return,
        KeyCode::Tab,
    ];
    for ch in "abcdefghijklmnopqrstuvwxyz0123456789-=[]\\;',./`".chars() {
        keys.push(KeyCode::Character(ch));
    }
    for number in 1..=24 {
        keys.push(KeyCode::Function(number));
    }
    for named in [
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
        keys.push(KeyCode::Named(named.to_owned()));
    }

    for key in keys {
        let code = keycode_of(&key).unwrap_or_else(|| panic!("missing keycode_of for {key:?}"));
        assert_eq!(
            key_code_of(code),
            Some(key.clone()),
            "round-trip failed for {key:?} ({code})"
        );
    }
}
