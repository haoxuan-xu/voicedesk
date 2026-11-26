//! Live X11 integration tests for multi-modifier chords (e.g. Left Control + Left Super) driven
//! by `xdotool` against a real X server such as Xvfb.
//!
//! Opt-in via `VOICEDECK_X11_LIVE_TEST=1` with `DISPLAY` set.

#[cfg(target_os = "linux")]
mod live {
    use std::env;
    use std::process::Command;
    use std::sync::mpsc::{Receiver, channel};
    use std::time::Duration;

    use dictation_api::HotkeySource;
    use dictation_types::{
        HotkeyBinding, HotkeyNotice, HotkeyTriggerMode, ModifierKey, ShortcutId, ShortcutState,
    };
    use platform_linux::{PlatformConfig, X11HotkeySource};

    const ARRIVES: Duration = Duration::from_secs(5);
    const QUIET: Duration = Duration::from_millis(350);

    fn require_live_display() -> String {
        let enabled = env::var("VOICEDECK_X11_LIVE_TEST")
            .ok()
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
        assert!(
            enabled,
            "set VOICEDECK_X11_LIVE_TEST=1 when running ignored live X11 chord test"
        );
        env::var("DISPLAY")
            .ok()
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
            .expect("DISPLAY must be set when running ignored live X11 chord test")
    }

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

    #[test]
    #[ignore = "requires X11 display (e.g. Xvfb), set VOICEDECK_X11_LIVE_TEST=1"]
    fn live_x11_multi_modifier_chord_press_release_interrupt_and_coexistence() {
        let display = require_live_display();
        let tuning = PlatformConfig::bundled().unwrap().x11;
        let source = X11HotkeySource::for_display(display.clone(), tuning).unwrap();
        source
            .register(HotkeyBinding::standalone_modifier(
                ShortcutId::new("lone-alt"),
                ModifierKey::LeftAlt,
                HotkeyTriggerMode::HoldToTalk,
            ))
            .unwrap();
        source
            .register(HotkeyBinding::modifier_combination(
                ShortcutId::new("ctrl-super"),
                vec![ModifierKey::LeftControl, ModifierKey::LeftMeta],
                HotkeyTriggerMode::HoldToTalk,
            ))
            .unwrap();

        let (tx, rx) = channel();
        source
            .listen(Box::new(move |notice| {
                let _ = tx.send(notice);
            }))
            .unwrap();

        xdotool(&display, &["keydown", "Control_L"]);
        assert!(rx.recv_timeout(QUIET).is_err());
        xdotool(&display, &["keydown", "Super_L"]);
        assert_eq!(
            recv_shortcut(&rx),
            ("ctrl-super".to_owned(), ShortcutState::Pressed)
        );
        xdotool(&display, &["keyup", "Super_L"]);
        assert_eq!(
            recv_shortcut(&rx),
            ("ctrl-super".to_owned(), ShortcutState::Released)
        );
        xdotool(&display, &["keyup", "Control_L"]);
        assert!(rx.recv_timeout(QUIET).is_err());

        xdotool(&display, &["keydown", "Super_L"]);
        assert!(rx.recv_timeout(QUIET).is_err());
        xdotool(&display, &["keydown", "Control_L"]);
        assert_eq!(
            recv_shortcut(&rx),
            ("ctrl-super".to_owned(), ShortcutState::Pressed)
        );
        xdotool(&display, &["keyup", "Control_L"]);
        assert_eq!(
            recv_shortcut(&rx),
            ("ctrl-super".to_owned(), ShortcutState::Released)
        );
        xdotool(&display, &["keyup", "Super_L"]);
        assert!(rx.recv_timeout(QUIET).is_err());

        xdotool(&display, &["keydown", "Control_L", "keydown", "Super_L"]);
        assert_eq!(
            recv_shortcut(&rx),
            ("ctrl-super".to_owned(), ShortcutState::Pressed)
        );
        xdotool(&display, &["key", "a"]);
        assert_eq!(
            recv_shortcut(&rx),
            ("ctrl-super".to_owned(), ShortcutState::Interrupted)
        );
        xdotool(&display, &["keyup", "Super_L", "keyup", "Control_L"]);
        assert!(rx.recv_timeout(QUIET).is_err());

        xdotool(&display, &["key", "Alt_L"]);
        assert_eq!(
            recv_shortcut(&rx),
            ("lone-alt".to_owned(), ShortcutState::Pressed)
        );
        assert_eq!(
            recv_shortcut(&rx),
            ("lone-alt".to_owned(), ShortcutState::Released)
        );

        source
            .register(HotkeyBinding::standalone_modifier(
                ShortcutId::new("lone-ctrl"),
                ModifierKey::LeftControl,
                HotkeyTriggerMode::HoldToTalk,
            ))
            .unwrap();
        xdotool(&display, &["keydown", "Control_L"]);
        assert_eq!(
            recv_shortcut(&rx),
            ("lone-ctrl".to_owned(), ShortcutState::Pressed)
        );
        xdotool(&display, &["keydown", "Super_L"]);
        assert_eq!(
            recv_shortcut(&rx),
            ("lone-ctrl".to_owned(), ShortcutState::Interrupted)
        );
        assert_eq!(
            recv_shortcut(&rx),
            ("ctrl-super".to_owned(), ShortcutState::Pressed)
        );
        xdotool(&display, &["keyup", "Super_L"]);
        assert_eq!(
            recv_shortcut(&rx),
            ("ctrl-super".to_owned(), ShortcutState::Released)
        );
        xdotool(&display, &["keyup", "Control_L"]);
        assert!(rx.recv_timeout(QUIET).is_err());

        source.stop_listening().unwrap();
    }
}
