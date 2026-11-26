use std::sync::mpsc::channel;
use std::time::Duration;

use dictation_api::HotkeySource;
use dictation_types::{CapturedKey, KeyCaptureEvent, KeyCaptureNotice, KeyCode, ModifierKey};
use platform_windows::keys::{key_code_of, virtual_key, vk};
use platform_windows::{
    Disposition, HookAction, InputEvent, InputKind, MouseButton, WindowsHotkeySource,
};

const WAIT: Duration = Duration::from_secs(2);
const QUIET: Duration = Duration::from_millis(80);

#[test]
fn captures_sided_modifiers_combinations_and_masks_win_alt_menus() {
    let source = WindowsHotkeySource::unwatched();
    let (tx, rx) = channel();
    source
        .start_key_capture(Box::new(move |notice| {
            let _ = tx.send(notice);
        }))
        .unwrap();

    assert_eq!(
        source.handle_input(InputEvent::new(
            InputKind::KeyDown { key: vk::RIGHT_ALT },
            1,
        )),
        HookAction::pass_through()
    );
    assert_eq!(
        rx.recv_timeout(WAIT).unwrap(),
        KeyCaptureNotice::Key(KeyCaptureEvent {
            key: CapturedKey::Modifier(ModifierKey::RightAlt),
            pressed: true,
            held_modifiers: vec![ModifierKey::RightAlt],
            repeat: false,
        })
    );
    assert_eq!(
        source.handle_input(InputEvent::new(
            InputKind::KeyDown { key: vk::RIGHT_ALT },
            2,
        )),
        HookAction::pass_through()
    );
    assert!(rx.recv_timeout(QUIET).is_err());

    let up_action =
        source.handle_input(InputEvent::new(InputKind::KeyUp { key: vk::RIGHT_ALT }, 3));
    assert_eq!(up_action, HookAction::pass_through_with_menu_mask());
    assert_eq!(
        rx.recv_timeout(WAIT).unwrap(),
        KeyCaptureNotice::Key(KeyCaptureEvent {
            key: CapturedKey::Modifier(ModifierKey::RightAlt),
            pressed: false,
            held_modifiers: vec![],
            repeat: false,
        })
    );

    source.handle_input(InputEvent::new(InputKind::KeyDown { key: vk::LEFT_WIN }, 4));
    let _ = rx.recv_timeout(WAIT).unwrap();

    let space_action =
        source.handle_input(InputEvent::new(InputKind::KeyDown { key: vk::SPACE }, 5));
    assert_eq!(space_action.disposition, Disposition::Swallow);
    assert!(space_action.mask_menu);
    assert_eq!(
        rx.recv_timeout(WAIT).unwrap(),
        KeyCaptureNotice::Key(KeyCaptureEvent {
            key: CapturedKey::Key(KeyCode::Space),
            pressed: true,
            held_modifiers: vec![ModifierKey::LeftMeta],
            repeat: false,
        })
    );

    assert_eq!(
        source.handle_input(InputEvent::new(InputKind::KeyDown { key: vk::SPACE }, 6)),
        HookAction::swallow()
    );
    assert!(rx.recv_timeout(QUIET).is_err());

    assert_eq!(
        source.handle_input(InputEvent::new(InputKind::KeyUp { key: vk::SPACE }, 7)),
        HookAction::swallow()
    );
    assert_eq!(
        rx.recv_timeout(WAIT).unwrap(),
        KeyCaptureNotice::Key(KeyCaptureEvent {
            key: CapturedKey::Key(KeyCode::Space),
            pressed: false,
            held_modifiers: vec![ModifierKey::LeftMeta],
            repeat: false,
        })
    );

    source.stop_key_capture().unwrap();
}

#[test]
fn captures_caps_lock_escape_f_keys_ignores_mouse_side_buttons_and_reports_stop() {
    let source = WindowsHotkeySource::unwatched();
    let (tx, rx) = channel();
    source
        .start_key_capture(Box::new(move |notice| {
            let _ = tx.send(notice);
        }))
        .unwrap();

    source.handle_input(InputEvent::new(
        InputKind::KeyDown { key: vk::CAPS_LOCK },
        1,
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
    source.handle_input(InputEvent::new(InputKind::KeyUp { key: vk::CAPS_LOCK }, 2));
    assert_eq!(
        rx.recv_timeout(WAIT).unwrap(),
        KeyCaptureNotice::Key(KeyCaptureEvent {
            key: CapturedKey::Modifier(ModifierKey::CapsLock),
            pressed: false,
            held_modifiers: vec![],
            repeat: false,
        })
    );

    let f13 = virtual_key(&KeyCode::Function(13)).unwrap();
    assert_eq!(
        source.handle_input(InputEvent::new(InputKind::KeyDown { key: f13 }, 3)),
        HookAction::swallow()
    );
    assert_eq!(
        rx.recv_timeout(WAIT).unwrap(),
        KeyCaptureNotice::Key(KeyCaptureEvent {
            key: CapturedKey::Key(KeyCode::Function(13)),
            pressed: true,
            held_modifiers: vec![],
            repeat: false,
        })
    );
    source.handle_input(InputEvent::new(InputKind::KeyUp { key: f13 }, 4));
    let _ = rx.recv_timeout(WAIT).unwrap();

    assert_eq!(
        source.handle_input(InputEvent::new(InputKind::KeyDown { key: vk::ESCAPE }, 5)),
        HookAction::swallow()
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

    for button in [
        MouseButton::Left,
        MouseButton::Right,
        MouseButton::SideBack,
        MouseButton::SideForward,
    ] {
        assert_eq!(
            source.handle_input(InputEvent::new(InputKind::MouseDown { button }, 6)),
            HookAction::pass_through()
        );
        assert_eq!(
            source.handle_input(InputEvent::new(InputKind::MouseUp { button }, 7)),
            HookAction::pass_through()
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
fn windows_key_code_of_round_trips_every_supported_key() {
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
        let code = virtual_key(&key).unwrap_or_else(|| panic!("missing virtual_key for {key:?}"));
        assert_eq!(
            key_code_of(code),
            Some(key.clone()),
            "round-trip failed for {key:?} (0x{code:02X})"
        );
    }
}
