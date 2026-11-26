//! Live X11 text-injection integration tests running against a real X server (such as Xvfb).
//!
//! Marked `#[ignore]` for default test runs; run with `--ignored` under `xvfb-run` and
//! `VOICEDECK_X11_LIVE_TEST=1`.

#[cfg(target_os = "linux")]
mod x11_live_support;

#[cfg(target_os = "linux")]
mod live {
    use std::thread;
    use std::time::{Duration, Instant};

    use dictation_api::TextInjector;
    use dictation_types::{ErrorKind, InjectionWarning, InsertMethod, PasteRead, PasteShortcut};
    use platform_linux::x11::keys::kc;
    use platform_linux::{InsertionTuning, PlatformConfig, X11TextInjector};
    use unicode_segmentation::UnicodeSegmentation;
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{self, ConnectionExt as _};
    use x11rb::protocol::xtest;
    use x11rb::rust_connection::RustConnection;
    use x11rb::wrapper::ConnectionExt as _;

    use crate::x11_live_support::{
        ExternalClipboardOwner, ExternalEntry, LiveTextWindow, clipboard_owner,
        read_clipboard_multiple, read_clipboard_target, require_live_display,
        snapshot_server_keymap,
    };

    fn send_xtest_key(conn: &RustConnection, root: xproto::Window, keycode: u8, press: bool) {
        let ev = if press {
            xproto::KEY_PRESS_EVENT
        } else {
            xproto::KEY_RELEASE_EVENT
        };
        xtest::fake_input(conn, ev, keycode, x11rb::CURRENT_TIME, root, 0, 0, 0).unwrap();
    }

    fn fast_tuning() -> InsertionTuning {
        let mut cfg = PlatformConfig::bundled().unwrap().insertion;
        cfg.restore_quiet_after_read_ms = 120;
        cfg.restore_unread_timeout_ms = 500;
        cfg.restore_after_failed_paste_ms = 150;
        cfg.replace_key_interval_ms = 2;
        cfg.typing_key_interval_ms = 2;
        cfg
    }

    #[test]
    #[ignore = "requires X11 display (e.g. Xvfb), set VOICEDECK_X11_LIVE_TEST=1"]
    fn live_x11_paste_and_restore_preserves_multiformat_and_incr_clipboard() {
        let display = require_live_display();
        let window = LiveTextWindow::spawn(&display, true);
        let injector =
            X11TextInjector::for_display(&display, fast_tuning(), PasteShortcut::Standard).unwrap();

        let big_png: Vec<u8> = (0..90_000usize).map(|i| (i % 251) as u8).collect();
        let _owner = ExternalClipboardOwner::spawn(
            &display,
            vec![
                ExternalEntry {
                    target: "UTF8_STRING".to_owned(),
                    type_name: "UTF8_STRING".to_owned(),
                    format: 8,
                    data: "original-文本".as_bytes().to_vec(),
                    force_incr_chunk: None,
                },
                ExternalEntry {
                    target: "image/png".to_owned(),
                    type_name: "image/png".to_owned(),
                    format: 8,
                    data: big_png.clone(),
                    force_incr_chunk: Some(16_384),
                },
            ],
        );

        let outcome = injector
            .insert("Hello 你好世界!", InsertMethod::PasteWithClipboardRestore)
            .unwrap();
        assert_eq!(outcome.method_used, InsertMethod::PasteWithClipboardRestore);
        assert_eq!(outcome.paste_read, Some(PasteRead::Read));
        assert!(outcome.clipboard_restored);
        assert_eq!(outcome.diagnostic, None);
        assert_eq!(
            window.wait_for_buffer("Hello 你好世界!", Duration::from_secs(2)),
            "Hello 你好世界!"
        );

        let (_, _, restored_text) = read_clipboard_target(&display, "UTF8_STRING")
            .expect("restored UTF8_STRING must be readable");
        assert_eq!(restored_text, "original-文本".as_bytes());

        let (png_type, png_fmt, restored_png) = read_clipboard_target(&display, "image/png")
            .expect("restored INCR image/png must be readable");
        assert_eq!(png_type, "image/png");
        assert_eq!(png_fmt, 8);
        assert_eq!(restored_png, big_png);

        window.clear();
        let second = injector
            .insert("second-paste", InsertMethod::PasteWithClipboardRestore)
            .unwrap();
        assert!(second.clipboard_restored);
        assert_eq!(second.paste_read, Some(PasteRead::Read));
        assert_eq!(
            window.wait_for_buffer("second-paste", Duration::from_secs(2)),
            "second-paste"
        );
        let (_, _, restored_again) = read_clipboard_target(&display, "image/png").unwrap();
        assert_eq!(restored_again, big_png);

        window.clear();
        let _partial_owner = ExternalClipboardOwner::spawn(
            &display,
            vec![
                ExternalEntry {
                    target: "UTF8_STRING".to_owned(),
                    type_name: "UTF8_STRING".to_owned(),
                    format: 8,
                    data: b"kept-safe".to_vec(),
                    force_incr_chunk: None,
                },
                ExternalEntry {
                    target: "application/x-voicedeck-test-proprietary".to_owned(),
                    type_name: "application/x-voicedeck-test-proprietary".to_owned(),
                    format: 8,
                    data: b"opaque".to_vec(),
                    force_incr_chunk: None,
                },
            ],
        );
        let outcome = injector
            .insert("pasted-2", InsertMethod::PasteWithClipboardRestore)
            .unwrap();
        assert!(outcome.clipboard_restored);
        assert_eq!(outcome.paste_read, Some(PasteRead::Read));
        assert!(
            outcome
                .diagnostic
                .as_deref()
                .is_some_and(|d| d.contains("part of the clipboard"))
        );
        let (_, _, restored) = read_clipboard_target(&display, "UTF8_STRING").unwrap();
        assert_eq!(restored, b"kept-safe");
    }

    #[test]
    #[ignore = "requires X11 display (e.g. Xvfb), set VOICEDECK_X11_LIVE_TEST=1"]
    fn live_x11_unread_paste_restores_clipboard_and_copy_fallback_keeps_text() {
        let display = require_live_display();
        let window = LiveTextWindow::spawn(&display, false);
        let injector =
            X11TextInjector::for_display(&display, fast_tuning(), PasteShortcut::Standard).unwrap();
        let _owner = ExternalClipboardOwner::spawn(
            &display,
            vec![ExternalEntry {
                target: "UTF8_STRING".to_owned(),
                type_name: "UTF8_STRING".to_owned(),
                format: 8,
                data: b"prior-clipboard".to_vec(),
                force_incr_chunk: None,
            }],
        );

        let outcome = injector
            .insert("unread-text", InsertMethod::PasteWithClipboardRestore)
            .unwrap();
        assert_eq!(outcome.paste_read, Some(PasteRead::Unread));
        assert!(outcome.clipboard_restored);
        assert!(window.paste_chords() >= 1);
        assert_eq!(window.buffer(), "");

        let (_, _, restored) = read_clipboard_target(&display, "UTF8_STRING").unwrap();
        assert_eq!(restored, b"prior-clipboard");

        let fallback = injector
            .copy_fallback("unread-text", "nothing took the pasted text", None)
            .unwrap();
        assert!(fallback.fallback_to_clipboard);
        assert_eq!(fallback.method_used, InsertMethod::CopyOnly);
        let (_, _, kept) = read_clipboard_target(&display, "UTF8_STRING").unwrap();
        assert_eq!(kept, b"unread-text");
    }

    #[test]
    #[ignore = "requires X11 display (e.g. Xvfb), set VOICEDECK_X11_LIVE_TEST=1"]
    fn live_x11_empty_unreadable_override_keeping_and_multiple_clipboard_cases() {
        let display = require_live_display();
        let window = LiveTextWindow::spawn(&display, true);
        let injector =
            X11TextInjector::for_display(&display, fast_tuning(), PasteShortcut::Standard).unwrap();

        {
            let (conn, _) = RustConnection::connect(Some(&display)).unwrap();
            let clip = conn
                .intern_atom(false, b"CLIPBOARD")
                .unwrap()
                .reply()
                .unwrap()
                .atom;
            conn.set_selection_owner(x11rb::NONE, clip, x11rb::CURRENT_TIME)
                .unwrap();
            conn.flush().unwrap();
        }
        assert_eq!(clipboard_owner(&display), x11rb::NONE);
        let outcome = injector
            .insert("from-empty", InsertMethod::PasteWithClipboardRestore)
            .unwrap();
        assert!(outcome.clipboard_restored);
        assert_eq!(outcome.paste_read, Some(PasteRead::Read));
        assert_eq!(clipboard_owner(&display), x11rb::NONE);
        assert_eq!(
            window.wait_for_buffer("from-empty", Duration::from_secs(2)),
            "from-empty"
        );

        window.clear();
        let _unreadable_owner = ExternalClipboardOwner::spawn(
            &display,
            vec![ExternalEntry {
                target: "application/x-proprietary-only".to_owned(),
                type_name: "application/x-proprietary-only".to_owned(),
                format: 8,
                data: b"secret-binary".to_vec(),
                force_incr_chunk: None,
            }],
        );
        let outcome = injector
            .insert("over-unreadable", InsertMethod::PasteWithClipboardRestore)
            .unwrap();
        assert!(!outcome.clipboard_restored);
        assert_eq!(outcome.paste_read, None);
        assert!(
            outcome
                .diagnostic
                .as_deref()
                .is_some_and(|d| d.contains("could not be read"))
        );
        assert_eq!(
            window.wait_for_buffer("over-unreadable", Duration::from_secs(2)),
            "over-unreadable"
        );

        window.clear();
        window.set_accept_paste(false);
        let mut long_wait = fast_tuning();
        long_wait.restore_unread_timeout_ms = 4000;
        injector.set_tuning(long_wait).unwrap();
        let _orig = ExternalClipboardOwner::spawn(
            &display,
            vec![ExternalEntry {
                target: "UTF8_STRING".to_owned(),
                type_name: "UTF8_STRING".to_owned(),
                format: 8,
                data: b"before-takeover".to_vec(),
                force_incr_chunk: None,
            }],
        );
        let display_clone = display.clone();
        let hijacker = thread::spawn(move || {
            thread::sleep(Duration::from_millis(120));
            let guard = ExternalClipboardOwner::spawn(
                &display_clone,
                vec![ExternalEntry {
                    target: "UTF8_STRING".to_owned(),
                    type_name: "UTF8_STRING".to_owned(),
                    format: 8,
                    data: b"hijacked-by-user".to_vec(),
                    force_incr_chunk: None,
                }],
            );
            thread::sleep(Duration::from_millis(400));
            drop(guard);
        });
        let started = Instant::now();
        let outcome = injector
            .insert("temporary", InsertMethod::PasteWithClipboardRestore)
            .unwrap();
        assert!(started.elapsed() < Duration::from_secs(2));
        assert!(!outcome.clipboard_restored);
        let (_, _, cur) = read_clipboard_target(&display, "UTF8_STRING").unwrap();
        assert_eq!(cur, b"hijacked-by-user");
        hijacker.join().unwrap();

        injector.set_tuning(fast_tuning()).unwrap();
        window.clear();
        window.set_accept_paste(true);
        let outcome = injector
            .insert("kept-文字", InsertMethod::PasteKeepingText)
            .unwrap();
        assert!(!outcome.clipboard_restored);
        assert_eq!(
            window.wait_for_buffer("kept-文字", Duration::from_secs(2)),
            "kept-文字"
        );
        let multi = read_clipboard_multiple(&display, &["UTF8_STRING", "STRING"]);
        assert_eq!(multi[0].as_deref(), Some("kept-文字".as_bytes()));
        assert_eq!(multi[1].as_deref(), Some(b"kept-??".as_slice()));
    }

    #[test]
    #[ignore = "requires X11 display (e.g. Xvfb), set VOICEDECK_X11_LIVE_TEST=1"]
    fn live_x11_simulated_typing_ascii_chinese_emoji_newlines_and_keymap_restore() {
        let display = require_live_display();
        let window = LiveTextWindow::spawn(&display, true);
        let injector =
            X11TextInjector::for_display(&display, fast_tuning(), PasteShortcut::Standard).unwrap();
        let _clip = ExternalClipboardOwner::spawn(
            &display,
            vec![ExternalEntry {
                target: "UTF8_STRING".to_owned(),
                type_name: "UTF8_STRING".to_owned(),
                format: 8,
                data: b"untouched-clip".to_vec(),
                force_incr_chunk: None,
            }],
        );

        let before_map = snapshot_server_keymap(&display);
        let text = "Hello, 你好世界! café 😀\nLine 2";
        let outcome = injector
            .insert(text, InsertMethod::SimulatedTyping)
            .unwrap();
        assert_eq!(outcome.method_used, InsertMethod::SimulatedTyping);
        assert!(!outcome.clipboard_restored);
        assert_eq!(outcome.paste_read, None);

        assert_eq!(window.wait_for_buffer(text, Duration::from_secs(3)), text);
        assert_eq!(window.return_keys(), 0);

        let after_map = snapshot_server_keymap(&display);
        assert_eq!(after_map, before_map);

        let (_, _, clip) = read_clipboard_target(&display, "UTF8_STRING").unwrap();
        assert_eq!(clip, b"untouched-clip");

        let (helper, screen_num) = RustConnection::connect(Some(&display)).unwrap();
        let root = helper.setup().roots[screen_num].root;
        window.clear();
        send_xtest_key(&helper, root, kc::LEFT_ALT, true);
        helper.sync().unwrap();
        let res = injector.insert("Hi你好", InsertMethod::SimulatedTyping);
        let keys_after = helper.query_keymap().unwrap().reply().unwrap().keys;
        send_xtest_key(&helper, root, kc::LEFT_ALT, false);
        helper.sync().unwrap();
        res.unwrap();
        assert_eq!(
            window.wait_for_buffer("Hi你好", Duration::from_secs(2)),
            "Hi你好"
        );
        let alt_down = keys_after[usize::from(kc::LEFT_ALT / 8)] & (1u8 << (kc::LEFT_ALT % 8)) != 0;
        assert!(alt_down, "held LeftAlt must be restored after typing");

        window.clear();
        send_xtest_key(&helper, root, kc::CAPS_LOCK, true);
        send_xtest_key(&helper, root, kc::CAPS_LOCK, false);
        helper.sync().unwrap();
        let caps_res = injector.insert("AbC1!", InsertMethod::SimulatedTyping);
        send_xtest_key(&helper, root, kc::CAPS_LOCK, true);
        send_xtest_key(&helper, root, kc::CAPS_LOCK, false);
        helper.sync().unwrap();
        caps_res.unwrap();
        assert_eq!(
            window.wait_for_buffer("AbC1!", Duration::from_secs(2)),
            "AbC1!"
        );
        assert_eq!(snapshot_server_keymap(&display), before_map);
    }

    #[test]
    #[ignore = "requires X11 display (e.g. Xvfb), set VOICEDECK_X11_LIVE_TEST=1"]
    fn live_x11_replace_pending_rewrites_chinese_combining_and_emoji_without_touching_stable() {
        let display = require_live_display();
        let window = LiveTextWindow::spawn(&display, true);
        let injector =
            X11TextInjector::for_display(&display, fast_tuning(), PasteShortcut::Standard).unwrap();
        let before_map = snapshot_server_keymap(&display);

        let updates: &[(&str, &str)] = &[
            ("", "你"),
            ("", "你好世"),
            ("你好", "时候"),
            ("你好", "世界 👨\u{200D}👩\u{200D}👧\u{200D}👦"),
            ("你好世界 ", "cafe\u{0301}"),
            ("你好世界 ", "café\n行2"),
            ("你好世界 café\n行2", ""),
        ];

        let mut committed = String::new();
        let mut shown_tail = String::new();
        for &(stable, pending) in updates {
            let newly_committed = stable.strip_prefix(&committed).unwrap();
            let next_tail = format!("{newly_committed}{pending}");
            let expected_full = format!("{stable}{pending}");

            let outcome = injector.replace_pending(&shown_tail, &next_tail).unwrap();
            assert_eq!(outcome.method_used, InsertMethod::SimulatedTyping);

            let got = window.wait_for_buffer(&expected_full, Duration::from_secs(3));
            assert_eq!(got, expected_full);
            assert!(got.starts_with(stable));
            assert!(
                got.graphemes(true).count() >= stable.graphemes(true).count(),
                "committed text must never be deleted"
            );
            committed = stable.to_owned();
            shown_tail = pending.to_owned();
        }
        assert_eq!(window.return_keys(), 0);
        assert_eq!(snapshot_server_keymap(&display), before_map);
    }

    #[test]
    #[ignore = "requires X11 display (e.g. Xvfb), set VOICEDECK_X11_LIVE_TEST=1"]
    fn live_x11_grab_keyboard_triggers_injection_warning_and_clears_on_ungrab() {
        let display = require_live_display();
        let _window = LiveTextWindow::spawn(&display, true);
        let injector =
            X11TextInjector::for_display(&display, fast_tuning(), PasteShortcut::Standard).unwrap();

        assert_eq!(injector.check_injection_warning(), None);

        let (grabber, screen_num) = RustConnection::connect(Some(&display)).unwrap();
        let root = grabber.setup().roots[screen_num].root;
        let grab_reply = grabber
            .grab_keyboard(
                false,
                root,
                x11rb::CURRENT_TIME,
                xproto::GrabMode::ASYNC,
                xproto::GrabMode::ASYNC,
            )
            .unwrap()
            .reply()
            .unwrap();
        assert_eq!(grab_reply.status, xproto::GrabStatus::SUCCESS);

        assert_eq!(
            injector.check_injection_warning(),
            Some(InjectionWarning::SecureInputActive)
        );

        grabber.ungrab_keyboard(x11rb::CURRENT_TIME).unwrap();
        grabber.flush().unwrap();
        let _ = grabber.get_input_focus().unwrap().reply();

        assert_eq!(injector.check_injection_warning(), None);
    }

    #[test]
    #[ignore = "requires X11 display (e.g. Xvfb), set VOICEDECK_X11_LIVE_TEST=1"]
    fn live_x11_injector_constructor_respects_session_environment() {
        let _ = require_live_display();
        match platform_linux::current_display_server() {
            platform_linux::DisplayServer::X11 => {
                X11TextInjector::new(PasteShortcut::Standard)
                    .expect("X11TextInjector::new() must succeed in a native X11 session");
            }
            platform_linux::DisplayServer::Wayland | platform_linux::DisplayServer::Unknown => {
                let err = X11TextInjector::new(PasteShortcut::Standard)
                    .err()
                    .expect("X11TextInjector::new() must fail outside a native X11 session");
                assert_eq!(err.kind, ErrorKind::Unsupported);
            }
        }
    }
}
