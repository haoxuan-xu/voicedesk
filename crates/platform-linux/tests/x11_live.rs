//! Live X11 integration tests that talk to a real X server (such as Xvfb) and inject real
//! keyboard/pointer input via `xdotool`.
//!
//! Marked `#[ignore]` for default test runs; run with `--ignored` under `xvfb-run` and
//! `VOICEDECK_X11_LIVE_TEST=1`.

#[cfg(target_os = "linux")]
mod x11_live_support;

#[cfg(target_os = "linux")]
mod live {
    use std::process::Command;
    use std::sync::mpsc::{Receiver, channel};
    use std::thread;
    use std::time::Duration;

    use super::x11_live_support::{require_live_display, spawn_ephemeral_xvfb};

    use dictation_api::HotkeySource;
    use dictation_types::{
        ErrorKind, HotkeyBinding, HotkeyNotice, HotkeyTriggerMode, KeyCode, ModifierKey,
        ShortcutId, ShortcutState,
    };
    use platform_linux::{PlatformConfig, X11HotkeySource};
    use x11rb::connection::Connection;
    use x11rb::protocol::Event;
    use x11rb::protocol::xproto::{self, ConnectionExt as _};
    use x11rb::rust_connection::RustConnection;

    const ARRIVES: Duration = Duration::from_secs(5);
    const QUIET: Duration = Duration::from_millis(350);

    fn xdotool(display: &str, args: &[&str]) {
        let status = Command::new("xdotool")
            .env("DISPLAY", display)
            .args(args)
            .status()
            .expect("xdotool must be installed to run live X11 tests");
        assert!(status.success(), "xdotool {args:?} failed with {status}");
    }

    fn recv_shortcut(rx: &Receiver<HotkeyNotice>) -> (String, ShortcutState) {
        match rx.recv_timeout(ARRIVES).expect("expected shortcut notice") {
            HotkeyNotice::Shortcut(ev) => (ev.binding_id.as_str().to_owned(), ev.state),
            HotkeyNotice::WatchingStopped => panic!("unexpected WatchingStopped"),
        }
    }

    fn drain_probe_key_presses(conn: &RustConnection) -> Vec<u8> {
        let _ = conn.get_input_focus().unwrap().reply();
        let mut keys = Vec::new();
        while let Ok(Some(ev)) = conn.poll_for_event() {
            if let Event::KeyPress(kp) = ev {
                keys.push(kp.detail);
            }
        }
        keys
    }

    fn focused_probe_window(display: &str) -> (RustConnection, xproto::Window) {
        let (conn, screen_num) = RustConnection::connect(Some(display)).unwrap();
        let root = conn.setup().roots[screen_num].root;
        let win = conn.generate_id().unwrap();
        conn.create_window(
            x11rb::COPY_FROM_PARENT as u8,
            win,
            root,
            0,
            0,
            200,
            200,
            0,
            xproto::WindowClass::INPUT_OUTPUT,
            x11rb::COPY_FROM_PARENT,
            &xproto::CreateWindowAux::new()
                .event_mask(xproto::EventMask::KEY_PRESS | xproto::EventMask::KEY_RELEASE),
        )
        .unwrap();
        conn.map_window(win).unwrap();
        conn.flush().unwrap();
        thread::sleep(Duration::from_millis(100));
        conn.set_input_focus(xproto::InputFocus::PARENT, win, x11rb::CURRENT_TIME)
            .unwrap();
        let _ = conn.get_input_focus().unwrap().reply();
        (conn, win)
    }

    #[test]
    #[ignore = "requires X11 display (e.g. Xvfb), set VOICEDECK_X11_LIVE_TEST=1"]
    fn live_x11_combinations_swallowing_locks_lone_modifiers_caps_mouse_and_escape() {
        let display = require_live_display();
        let tuning = PlatformConfig::bundled().unwrap().x11;
        assert_eq!(
            X11HotkeySource::for_display("", tuning).err().unwrap().kind,
            ErrorKind::Unsupported
        );

        let (probe_conn, _probe_win) = focused_probe_window(&display);
        let source = X11HotkeySource::for_display(display.clone(), tuning).unwrap();
        source
            .register(HotkeyBinding::combination(
                ShortcutId::new("combo"),
                vec![ModifierKey::LeftControl],
                KeyCode::Space,
                HotkeyTriggerMode::HoldToTalk,
            ))
            .unwrap();
        source
            .register(HotkeyBinding::standalone_modifier(
                ShortcutId::new("lone"),
                ModifierKey::LeftAlt,
                HotkeyTriggerMode::HoldToTalk,
            ))
            .unwrap();
        source
            .register(HotkeyBinding::standalone_modifier(
                ShortcutId::new("caps"),
                ModifierKey::CapsLock,
                HotkeyTriggerMode::ToggleOnPress,
            ))
            .unwrap();
        source
            .register(HotkeyBinding::standalone_modifier(
                ShortcutId::new("side"),
                ModifierKey::MouseSideBack,
                HotkeyTriggerMode::HoldToTalk,
            ))
            .unwrap();

        let (tx, rx) = channel();
        source
            .listen(Box::new(move |notice| {
                let _ = tx.send(notice);
            }))
            .unwrap();
        let _ = drain_probe_key_presses(&probe_conn);

        xdotool(
            &display,
            &["keydown", "Control_L", "key", "space", "keyup", "Control_L"],
        );
        assert_eq!(
            recv_shortcut(&rx),
            ("combo".to_owned(), ShortcutState::Pressed)
        );
        assert_eq!(
            recv_shortcut(&rx),
            ("combo".to_owned(), ShortcutState::Released)
        );
        thread::sleep(Duration::from_millis(80));
        let received = drain_probe_key_presses(&probe_conn);
        assert!(
            !received.contains(&platform_linux::x11::keys::kc::SPACE),
            "bound LeftControl+Space must be swallowed, probe saw {received:?}"
        );

        xdotool(&display, &["keydown", "Control_L"]);
        xdotool(&display, &["keydown", "space"]);
        assert_eq!(
            recv_shortcut(&rx),
            ("combo".to_owned(), ShortcutState::Pressed)
        );
        xdotool(&display, &["keyup", "space"]);
        assert_eq!(
            recv_shortcut(&rx),
            ("combo".to_owned(), ShortcutState::Released)
        );
        xdotool(&display, &["keydown", "space"]);
        assert_eq!(
            recv_shortcut(&rx),
            ("combo".to_owned(), ShortcutState::Pressed)
        );
        xdotool(&display, &["key", "a"]);
        assert_eq!(
            recv_shortcut(&rx),
            ("combo".to_owned(), ShortcutState::Interrupted)
        );
        xdotool(&display, &["keyup", "space"]);
        xdotool(&display, &["keyup", "Control_L"]);

        xdotool(
            &display,
            &["keydown", "Control_R", "key", "space", "keyup", "Control_R"],
        );
        assert!(
            rx.recv_timeout(QUIET).is_err(),
            "RightControl+Space must not trigger LeftControl+Space"
        );
        let received = drain_probe_key_presses(&probe_conn);
        assert!(
            received.contains(&platform_linux::x11::keys::kc::SPACE),
            "unbound RightControl+Space must replay to the focused window, probe saw {received:?}"
        );

        xdotool(&display, &["key", "Caps_Lock"]);
        assert_eq!(
            recv_shortcut(&rx),
            ("caps".to_owned(), ShortcutState::Pressed)
        );
        assert_eq!(
            recv_shortcut(&rx),
            ("caps".to_owned(), ShortcutState::Released)
        );

        xdotool(
            &display,
            &["keydown", "Control_L", "key", "space", "keyup", "Control_L"],
        );
        assert_eq!(
            recv_shortcut(&rx),
            ("combo".to_owned(), ShortcutState::Pressed)
        );
        assert_eq!(
            recv_shortcut(&rx),
            ("combo".to_owned(), ShortcutState::Released)
        );

        xdotool(&display, &["key", "Caps_Lock"]);
        assert_eq!(
            recv_shortcut(&rx),
            ("caps".to_owned(), ShortcutState::Pressed)
        );
        assert_eq!(
            recv_shortcut(&rx),
            ("caps".to_owned(), ShortcutState::Released)
        );

        xdotool(&display, &["key", "Alt_L"]);
        assert_eq!(
            recv_shortcut(&rx),
            ("lone".to_owned(), ShortcutState::Pressed)
        );
        assert_eq!(
            recv_shortcut(&rx),
            ("lone".to_owned(), ShortcutState::Released)
        );

        xdotool(&display, &["click", "8"]);
        assert_eq!(
            recv_shortcut(&rx),
            ("side".to_owned(), ShortcutState::Pressed)
        );
        assert_eq!(
            recv_shortcut(&rx),
            ("side".to_owned(), ShortcutState::Released)
        );

        source
            .register(HotkeyBinding::combination(
                ShortcutId::new("cancel-dictation"),
                vec![],
                KeyCode::Escape,
                HotkeyTriggerMode::ToggleOnPress,
            ))
            .unwrap();
        let _ = drain_probe_key_presses(&probe_conn);
        xdotool(&display, &["key", "Escape"]);
        assert_eq!(
            recv_shortcut(&rx),
            ("cancel-dictation".to_owned(), ShortcutState::Pressed)
        );
        assert_eq!(
            recv_shortcut(&rx),
            ("cancel-dictation".to_owned(), ShortcutState::Released)
        );
        thread::sleep(Duration::from_millis(80));
        let received = drain_probe_key_presses(&probe_conn);
        assert!(
            !received.contains(&platform_linux::x11::keys::kc::ESCAPE),
            "Escape must be swallowed while registered, probe saw {received:?}"
        );

        source
            .unregister(&ShortcutId::new("cancel-dictation"))
            .unwrap();
        let _ = drain_probe_key_presses(&probe_conn);
        xdotool(&display, &["key", "Escape"]);
        assert!(rx.recv_timeout(QUIET).is_err());
        let received = drain_probe_key_presses(&probe_conn);
        assert!(
            received.contains(&platform_linux::x11::keys::kc::ESCAPE),
            "Escape must reach the focused window after unregistering, probe saw {received:?}"
        );

        source.stop_listening().unwrap();
        assert!(!source.is_listening());
        xdotool(&display, &["key", "Alt_L"]);
        assert!(rx.recv_timeout(QUIET).is_err());
    }

    #[test]
    #[ignore = "requires Xvfb, set VOICEDECK_X11_LIVE_TEST=1"]
    fn live_x11_disconnect_emits_interrupted_and_watching_stopped() {
        let _ = require_live_display();
        let mut xvfb =
            spawn_ephemeral_xvfb().expect("Xvfb must be installed to run live X11 disconnect test");
        let display = xvfb.display().to_owned();
        let tuning = PlatformConfig::bundled().unwrap().x11;
        let source = X11HotkeySource::for_display(display.clone(), tuning).unwrap();
        source
            .register(HotkeyBinding::standalone_modifier(
                ShortcutId::new("lone"),
                ModifierKey::LeftAlt,
                HotkeyTriggerMode::HoldToTalk,
            ))
            .unwrap();
        let (tx, rx) = channel();
        source
            .listen(Box::new(move |notice| {
                let _ = tx.send(notice);
            }))
            .unwrap();

        xdotool(&display, &["keydown", "Alt_L"]);
        assert_eq!(
            recv_shortcut(&rx),
            ("lone".to_owned(), ShortcutState::Pressed)
        );

        xvfb.kill();

        assert_eq!(
            recv_shortcut(&rx),
            ("lone".to_owned(), ShortcutState::Interrupted)
        );
        assert_eq!(
            rx.recv_timeout(ARRIVES).expect("expected WatchingStopped"),
            HotkeyNotice::WatchingStopped
        );
        assert!(!source.is_listening());
    }

    #[test]
    #[ignore = "requires X11 display (e.g. Xvfb), set VOICEDECK_X11_LIVE_TEST=1"]
    fn live_x11_constructor_respects_session_environment() {
        let _ = require_live_display();
        let session = platform_linux::current_display_server();
        match session {
            platform_linux::DisplayServer::X11 => {
                X11HotkeySource::new().expect("X11HotkeySource::new() must succeed in X11 session");
            }
            platform_linux::DisplayServer::Wayland | platform_linux::DisplayServer::Unknown => {
                let err = X11HotkeySource::new()
                    .err()
                    .expect("X11HotkeySource::new() must fail outside X11");
                assert_eq!(err.kind, ErrorKind::Unsupported);
            }
        }
    }
}
