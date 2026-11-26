//! Live X11 test verifying that `X11TextInjector` copies immediately without waiting for the
//! unread paste timeout when the focused X11 window belongs to the current process (`_NET_WM_PID`).
//!
//! Opt-in via `VOICEDECK_X11_LIVE_TEST=1` with `DISPLAY` set.

#[cfg(target_os = "linux")]
#[allow(unused_imports)]
mod x11_live_support;

#[cfg(target_os = "linux")]
mod live {
    use std::time::{Duration, Instant};

    use dictation_api::TextInjector;
    use dictation_types::{InsertMethod, PasteShortcut};
    use platform_linux::{PlatformConfig, X11TextInjector};
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{self, AtomEnum, ConnectionExt as _, PropMode};
    use x11rb::rust_connection::RustConnection;
    use x11rb::wrapper::ConnectionExt as _;

    use crate::x11_live_support::{intern, read_clipboard_target, require_live_display};

    #[test]
    #[ignore = "requires X11 display (e.g. Xvfb), set VOICEDECK_X11_LIVE_TEST=1"]
    fn live_x11_self_foreground_window_copies_immediately_without_waiting() {
        let display = require_live_display();
        let (conn, screen_num) = RustConnection::connect(Some(&display)).unwrap();
        let root = conn.setup().roots[screen_num].root;

        let top = conn.generate_id().unwrap();
        let child = conn.generate_id().unwrap();
        let aux = xproto::CreateWindowAux::new().event_mask(xproto::EventMask::KEY_PRESS);
        conn.create_window(
            x11rb::COPY_FROM_PARENT as u8,
            top,
            root,
            0,
            0,
            100,
            100,
            0,
            xproto::WindowClass::INPUT_OUTPUT,
            x11rb::COPY_FROM_PARENT,
            &aux,
        )
        .unwrap()
        .check()
        .unwrap();
        conn.create_window(
            x11rb::COPY_FROM_PARENT as u8,
            child,
            top,
            0,
            0,
            80,
            80,
            0,
            xproto::WindowClass::INPUT_OUTPUT,
            x11rb::COPY_FROM_PARENT,
            &aux,
        )
        .unwrap()
        .check()
        .unwrap();

        let net_wm_pid = intern(&conn, "_NET_WM_PID");
        conn.change_property32(
            PropMode::REPLACE,
            top,
            net_wm_pid,
            AtomEnum::CARDINAL,
            &[std::process::id()],
        )
        .unwrap()
        .check()
        .unwrap();

        conn.map_window(top).unwrap().check().unwrap();
        conn.map_window(child).unwrap().check().unwrap();
        conn.set_input_focus(xproto::InputFocus::PARENT, child, x11rb::CURRENT_TIME)
            .unwrap()
            .check()
            .unwrap();
        conn.sync().unwrap();

        let tuning = PlatformConfig::bundled().unwrap().insertion;
        let injector =
            X11TextInjector::for_display(&display, tuning, PasteShortcut::Standard).unwrap();

        let started = Instant::now();
        let outcome = injector
            .insert("copied for self", InsertMethod::PasteWithClipboardRestore)
            .unwrap();
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "self-foreground paste must not wait for the 8000ms unread timeout"
        );
        assert_eq!(outcome.method_used, InsertMethod::CopyOnly);
        assert!(outcome.fallback_to_clipboard);
        assert!(!outcome.clipboard_restored);
        assert_eq!(outcome.paste_read, None);

        let (_, _, data) =
            read_clipboard_target(&display, "UTF8_STRING").expect("text must be on X11 clipboard");
        assert_eq!(data, b"copied for self");

        let _ = conn.sync();
        while let Ok(Some(ev)) = conn.poll_for_event() {
            assert!(
                !matches!(ev, x11rb::protocol::Event::KeyPress(_)),
                "unexpected KeyPress delivered to self window: {ev:?}"
            );
        }

        injector.set_self_accepts_input(|| true);
        let accepted = injector
            .insert("for self input", InsertMethod::PasteKeepingText)
            .unwrap();
        assert_eq!(accepted.method_used, InsertMethod::PasteKeepingText);
        assert!(!accepted.fallback_to_clipboard);
        let _ = conn.sync();
        let mut saw_key_press = false;
        while let Ok(Some(ev)) = conn.poll_for_event() {
            if matches!(ev, x11rb::protocol::Event::KeyPress(_)) {
                saw_key_press = true;
            }
        }
        assert!(
            saw_key_press,
            "expected synthetic paste KeyPress when self_accepts_input is true"
        );

        let _ = conn.destroy_window(child);
        let _ = conn.destroy_window(top);
        let _ = conn.flush();
    }
}
