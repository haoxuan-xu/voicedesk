//! Live X11 tests verifying configurable paste shortcuts (`Ctrl+Shift+V` and `Shift+Insert`)
//! against a real X server (such as Xvfb), including clipboard restoration and synthetic-key
//! suppression when paired with [`platform_linux::X11HotkeySource`].
//!
//! Opt-in via `VOICEDECK_X11_LIVE_TEST=1` with `DISPLAY` set.

#[cfg(target_os = "linux")]
mod x11_live_support;

#[cfg(target_os = "linux")]
mod live {
    use std::process::Command;
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    use dictation_api::{HotkeySource, TextInjector};
    use dictation_types::{
        HotkeyBinding, HotkeyNotice, HotkeyTriggerMode, InsertMethod, ModifierKey, PasteRead,
        PasteShortcut, ShortcutId, ShortcutState,
    };
    use platform_linux::{InsertionTuning, PlatformConfig, X11HotkeySource, X11TextInjector};

    use crate::x11_live_support::{
        ExternalClipboardOwner, ExternalEntry, LiveTextWindow, read_clipboard_target,
        require_live_display,
    };

    const WAIT: Duration = Duration::from_secs(3);
    const QUIET: Duration = Duration::from_millis(250);

    fn fast_tuning() -> InsertionTuning {
        let mut cfg = PlatformConfig::bundled().unwrap().insertion;
        cfg.restore_quiet_after_read_ms = 120;
        cfg.restore_unread_timeout_ms = 500;
        cfg.restore_after_failed_paste_ms = 150;
        cfg.replace_key_interval_ms = 2;
        cfg.typing_key_interval_ms = 2;
        cfg
    }

    fn xdotool(display: &str, args: &[&str]) {
        let status = Command::new("xdotool")
            .env("DISPLAY", display)
            .args(args)
            .status()
            .expect("xdotool must be installed for live X11 tests");
        assert!(status.success(), "xdotool {args:?} failed with {status}");
    }

    fn recv_shortcut(rx: &mpsc::Receiver<HotkeyNotice>) -> (String, ShortcutState) {
        match rx
            .recv_timeout(WAIT)
            .expect("timed out waiting for shortcut")
        {
            HotkeyNotice::Shortcut(ev) => (ev.binding_id.as_str().to_owned(), ev.state),
            HotkeyNotice::WatchingStopped => panic!("unexpected WatchingStopped"),
        }
    }

    #[test]
    #[ignore = "requires X11 display (e.g. Xvfb), set VOICEDECK_X11_LIVE_TEST=1"]
    fn live_x11_ctrl_shift_v_reaches_terminal_like_window_and_restores_clipboard() {
        let display = require_live_display();
        let window = LiveTextWindow::spawn_for_shortcut(&display, PasteShortcut::CtrlShiftV, true);
        let injector =
            X11TextInjector::for_display(&display, fast_tuning(), PasteShortcut::Standard).unwrap();
        let _owner = ExternalClipboardOwner::spawn(
            &display,
            vec![ExternalEntry {
                target: "UTF8_STRING".to_owned(),
                type_name: "UTF8_STRING".to_owned(),
                format: 8,
                data: "original-clip".as_bytes().to_vec(),
                force_incr_chunk: None,
            }],
        );

        let unread = injector
            .insert("should-not-paste", InsertMethod::PasteWithClipboardRestore)
            .unwrap();
        assert_eq!(unread.paste_read, Some(PasteRead::Unread));
        assert!(unread.clipboard_restored);
        assert_eq!(window.buffer(), "");
        assert_eq!(window.received_shortcuts(), [PasteShortcut::Standard]);

        window.clear();
        injector.set_paste_shortcut(PasteShortcut::CtrlShiftV);
        let outcome = injector
            .insert("Hello 终端!", InsertMethod::PasteWithClipboardRestore)
            .unwrap();
        assert_eq!(outcome.method_used, InsertMethod::PasteWithClipboardRestore);
        assert_eq!(outcome.paste_read, Some(PasteRead::Read));
        assert!(outcome.clipboard_restored);
        assert_eq!(outcome.diagnostic, None);
        assert_eq!(window.received_shortcuts(), [PasteShortcut::CtrlShiftV]);
        assert_eq!(
            window.wait_for_buffer("Hello 终端!", Duration::from_secs(2)),
            "Hello 终端!"
        );

        let (_, _, restored) = read_clipboard_target(&display, "UTF8_STRING")
            .expect("restored UTF8_STRING must be readable");
        assert_eq!(restored, b"original-clip");
    }

    #[test]
    #[ignore = "requires X11 display (e.g. Xvfb), set VOICEDECK_X11_LIVE_TEST=1"]
    fn live_x11_shift_insert_reaches_target_window_and_restores_clipboard() {
        let display = require_live_display();
        let window = LiveTextWindow::spawn_for_shortcut(&display, PasteShortcut::ShiftInsert, true);
        let injector =
            X11TextInjector::for_display(&display, fast_tuning(), PasteShortcut::ShiftInsert)
                .unwrap();
        let _owner = ExternalClipboardOwner::spawn(
            &display,
            vec![ExternalEntry {
                target: "UTF8_STRING".to_owned(),
                type_name: "UTF8_STRING".to_owned(),
                format: 8,
                data: "prior-text".as_bytes().to_vec(),
                force_incr_chunk: None,
            }],
        );

        let outcome = injector
            .insert("Shift+Insert 你好", InsertMethod::PasteWithClipboardRestore)
            .unwrap();
        assert_eq!(outcome.paste_read, Some(PasteRead::Read));
        assert!(outcome.clipboard_restored);
        assert_eq!(window.received_shortcuts(), [PasteShortcut::ShiftInsert]);
        assert_eq!(
            window.wait_for_buffer("Shift+Insert 你好", Duration::from_secs(2)),
            "Shift+Insert 你好"
        );

        let (_, _, restored) = read_clipboard_target(&display, "UTF8_STRING")
            .expect("restored UTF8_STRING must be readable");
        assert_eq!(restored, b"prior-text");
    }

    #[test]
    #[ignore = "requires X11 display (e.g. Xvfb), set VOICEDECK_X11_LIVE_TEST=1"]
    fn live_x11_ctrl_shift_v_and_shift_insert_go_through_synthetic_key_suppression() {
        let display = require_live_display();
        let config = PlatformConfig::bundled().unwrap();
        let source = X11HotkeySource::for_display(display.clone(), config.x11).unwrap();
        let injector = X11TextInjector::for_display(
            display.clone(),
            config.insertion.clone(),
            PasteShortcut::CtrlShiftV,
        )
        .unwrap();

        source
            .register(HotkeyBinding::standalone_modifier(
                ShortcutId::new("lone-ctrl"),
                ModifierKey::LeftControl,
                HotkeyTriggerMode::ToggleOnPress,
            ))
            .unwrap();
        source
            .register(HotkeyBinding::standalone_modifier(
                ShortcutId::new("lone-shift"),
                ModifierKey::LeftShift,
                HotkeyTriggerMode::ToggleOnPress,
            ))
            .unwrap();
        source
            .register(HotkeyBinding::standalone_modifier(
                ShortcutId::new("hold-alt"),
                ModifierKey::LeftAlt,
                HotkeyTriggerMode::HoldToTalk,
            ))
            .unwrap();

        let (tx, rx) = mpsc::channel();
        source
            .listen(Box::new(move |notice| {
                let _ = tx.send(notice);
            }))
            .unwrap();

        injector
            .insert("ctrl-shift-v", InsertMethod::PasteKeepingText)
            .unwrap();
        injector.set_paste_shortcut(PasteShortcut::ShiftInsert);
        injector
            .insert("shift-insert", InsertMethod::PasteKeepingText)
            .unwrap();
        assert!(
            rx.recv_timeout(QUIET).is_err(),
            "synthetic Ctrl+Shift+V / Shift+Insert must not trigger bound modifier shortcuts"
        );

        thread::sleep(Duration::from_millis(
            config.x11.synthetic_key_suppression_ms + 50,
        ));
        xdotool(&display, &["keydown", "Alt_L"]);
        assert_eq!(
            recv_shortcut(&rx),
            ("hold-alt".to_owned(), ShortcutState::Pressed)
        );
        injector.set_paste_shortcut(PasteShortcut::CtrlShiftV);
        injector
            .insert("during-hold", InsertMethod::PasteKeepingText)
            .unwrap();
        injector.set_paste_shortcut(PasteShortcut::ShiftInsert);
        injector
            .insert("during-hold-2", InsertMethod::PasteKeepingText)
            .unwrap();
        assert!(
            rx.recv_timeout(QUIET).is_err(),
            "pasting with Ctrl+Shift+V or Shift+Insert while holding LeftAlt must not interrupt HoldToTalk"
        );
        thread::sleep(Duration::from_millis(
            config.x11.synthetic_key_suppression_ms + 50,
        ));
        xdotool(&display, &["keyup", "Alt_L"]);
        assert_eq!(
            recv_shortcut(&rx),
            ("hold-alt".to_owned(), ShortcutState::Released)
        );

        xdotool(&display, &["key", "Shift_L"]);
        assert_eq!(
            recv_shortcut(&rx),
            ("lone-shift".to_owned(), ShortcutState::Pressed)
        );
        assert_eq!(
            recv_shortcut(&rx),
            ("lone-shift".to_owned(), ShortcutState::Released)
        );

        source.stop_listening().unwrap();
    }
}
