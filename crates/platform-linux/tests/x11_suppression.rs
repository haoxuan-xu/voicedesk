//! Tests for X11 synthetic key suppression: synthetic keystrokes emitted during text insertion
//! must neither trigger nor interrupt shortcuts, while unrelated keys and post-window user input
//! continue working normally.

use std::sync::{Arc, mpsc};
use std::time::Duration;

use dictation_api::HotkeySource;
use dictation_types::{
    HotkeyBinding, HotkeyNotice, HotkeyTriggerMode, KeyCode, ModifierKey, ShortcutId, ShortcutState,
};
use platform_linux::x11::keys::{kc, keycode_of};
use platform_linux::x11::{
    Disposition, InputEvent, InputKind, KeyDirection, SyntheticKeySuppression, X11HotkeySource,
};

const WINDOW_MS: u64 = 100;
const ARRIVES: Duration = Duration::from_secs(2);
const QUIET: Duration = Duration::from_millis(80);

fn char_kc(ch: char) -> u8 {
    keycode_of(&KeyCode::Character(ch)).expect("character keycode")
}

fn key_down(keycode: u8, timestamp_ms: u64) -> InputEvent {
    InputEvent::new(
        InputKind::KeyDown {
            keycode,
            repeat: false,
        },
        timestamp_ms,
    )
}

fn key_up(keycode: u8, timestamp_ms: u64) -> InputEvent {
    InputEvent::new(InputKind::KeyUp { keycode }, timestamp_ms)
}

fn recv_shortcut(rx: &mpsc::Receiver<HotkeyNotice>) -> (String, ShortcutState) {
    match rx.recv_timeout(ARRIVES).expect("expected shortcut notice") {
        HotkeyNotice::Shortcut(ev) => (ev.binding_id.as_str().to_owned(), ev.state),
        HotkeyNotice::WatchingStopped => panic!("unexpected WatchingStopped"),
    }
}

#[test]
fn suppression_covers_active_scope_and_trailing_window_per_keycode() {
    let v_kc = char_kc('v');
    let suppression = SyntheticKeySuppression::new();
    assert!(!suppression.is_suppressed(kc::LEFT_CONTROL, KeyDirection::Down, 10, WINDOW_MS));
    assert!(!suppression.is_suppressed(kc::LEFT_CONTROL, KeyDirection::Up, 10, WINDOW_MS));

    let guard = suppression.guard([kc::LEFT_CONTROL, v_kc]);
    assert!(suppression.is_suppressed(kc::LEFT_CONTROL, KeyDirection::Down, 10, WINDOW_MS));
    assert!(suppression.is_suppressed(v_kc, KeyDirection::Down, 10, WINDOW_MS));
    assert!(!suppression.is_suppressed(kc::RIGHT_CONTROL, KeyDirection::Down, 10, WINDOW_MS));
    assert!(!suppression.is_suppressed(kc::ESCAPE, KeyDirection::Down, 10, WINDOW_MS));

    guard.finish_at(100);
    assert!(suppression.is_suppressed(kc::LEFT_CONTROL, KeyDirection::Down, 100, WINDOW_MS));
    assert!(suppression.is_suppressed(kc::LEFT_CONTROL, KeyDirection::Up, 200, WINDOW_MS));
    assert!(suppression.is_suppressed(v_kc, KeyDirection::Down, 200, WINDOW_MS));
    assert!(!suppression.is_suppressed(kc::LEFT_CONTROL, KeyDirection::Down, 201, WINDOW_MS));
    assert!(!suppression.is_suppressed(v_kc, KeyDirection::Down, 201, WINDOW_MS));
}

#[test]
fn overlapping_scopes_keep_keycode_suppressed_until_last_scope_finishes() {
    let suppression = SyntheticKeySuppression::new();
    let outer = suppression.guard([kc::RIGHT_CONTROL]);
    let inner = suppression.guard([kc::RIGHT_CONTROL]);

    inner.finish_at(100);
    assert!(suppression.is_suppressed(kc::RIGHT_CONTROL, KeyDirection::Down, 500, WINDOW_MS));

    outer.finish_at(500);
    assert!(suppression.is_suppressed(kc::RIGHT_CONTROL, KeyDirection::Down, 600, WINDOW_MS));
    assert!(!suppression.is_suppressed(kc::RIGHT_CONTROL, KeyDirection::Down, 601, WINDOW_MS));
}

#[test]
fn shared_registry_shares_within_same_display_and_isolates_different_displays() {
    let a1 = SyntheticKeySuppression::shared_for_display(Some(":91"));
    let a2 = SyntheticKeySuppression::shared_for_display(Some(" :91 "));
    let b = SyntheticKeySuppression::shared_for_display(Some(":92"));

    assert!(Arc::ptr_eq(&a1, &a2));
    assert!(!Arc::ptr_eq(&a1, &b));
}

#[test]
fn synthetic_paste_does_not_trigger_bound_lone_control_or_swallow_grabbed_combo() {
    let suppression = Arc::new(SyntheticKeySuppression::new());
    let source = X11HotkeySource::unwatched_with_suppression(Arc::clone(&suppression), WINDOW_MS);
    source
        .register(HotkeyBinding::standalone_modifier(
            ShortcutId::new("lone-ctrl"),
            ModifierKey::LeftControl,
            HotkeyTriggerMode::ToggleOnPress,
        ))
        .unwrap();
    source
        .register(HotkeyBinding::combination(
            ShortcutId::new("ctrl-v"),
            vec![ModifierKey::LeftControl],
            KeyCode::Character('v'),
            HotkeyTriggerMode::ToggleOnPress,
        ))
        .unwrap();

    let (tx, rx) = mpsc::channel();
    source
        .listen(Box::new(move |notice| {
            let _ = tx.send(notice);
        }))
        .unwrap();

    let v_kc = char_kc('v');
    let guard = suppression.guard([kc::LEFT_CONTROL, v_kc]);
    assert_eq!(
        source.handle_input(key_down(kc::LEFT_CONTROL, 100)),
        Disposition::PassThrough
    );
    assert!(!source.should_swallow_grabbed_key(v_kc, 101));
    assert_eq!(
        source.handle_input(key_down(v_kc, 101)),
        Disposition::PassThrough
    );
    assert_eq!(
        source.handle_input(key_up(v_kc, 102)),
        Disposition::PassThrough
    );
    guard.finish_at(103);
    assert_eq!(
        source.handle_input(key_up(kc::LEFT_CONTROL, 150)),
        Disposition::PassThrough
    );
    assert!(!source.should_swallow_grabbed_key(v_kc, 150));
    assert!(
        rx.recv_timeout(QUIET).is_err(),
        "synthetic paste must not trigger shortcuts"
    );

    source.handle_input(key_down(kc::LEFT_CONTROL, 250));
    source.handle_input(key_up(kc::LEFT_CONTROL, 260));
    assert_eq!(
        recv_shortcut(&rx),
        ("lone-ctrl".to_owned(), ShortcutState::Pressed)
    );
    assert_eq!(
        recv_shortcut(&rx),
        ("lone-ctrl".to_owned(), ShortcutState::Released)
    );
}

#[test]
fn synthetic_modifier_release_and_typing_do_not_interrupt_held_hold_to_talk_modifier() {
    let suppression = Arc::new(SyntheticKeySuppression::new());
    let source = X11HotkeySource::unwatched_with_suppression(Arc::clone(&suppression), WINDOW_MS);
    source
        .register(HotkeyBinding::standalone_modifier(
            ShortcutId::new("dictate"),
            ModifierKey::RightControl,
            HotkeyTriggerMode::HoldToTalk,
        ))
        .unwrap();
    source
        .register(HotkeyBinding::combination(
            ShortcutId::new("cancel-dictation"),
            vec![],
            KeyCode::Escape,
            HotkeyTriggerMode::ToggleOnPress,
        ))
        .unwrap();

    let (tx, rx) = mpsc::channel();
    source
        .listen(Box::new(move |notice| {
            let _ = tx.send(notice);
        }))
        .unwrap();

    source.handle_input(key_down(kc::RIGHT_CONTROL, 10));
    assert_eq!(
        recv_shortcut(&rx),
        ("dictate".to_owned(), ShortcutState::Pressed)
    );

    let h_kc = char_kc('h');
    let i_kc = char_kc('i');
    let mods_guard = suppression.guard([kc::RIGHT_CONTROL]);
    source.handle_input(key_up(kc::RIGHT_CONTROL, 20));
    let keys_guard = suppression.guard([kc::BACKSPACE, h_kc, i_kc]);
    source.handle_input(key_down(kc::BACKSPACE, 25));
    source.handle_input(key_up(kc::BACKSPACE, 26));
    source.handle_input(key_down(h_kc, 30));
    source.handle_input(key_up(h_kc, 31));
    source.handle_input(key_down(i_kc, 35));
    source.handle_input(key_up(i_kc, 36));
    keys_guard.finish_at(40);
    source.handle_input(key_down(kc::RIGHT_CONTROL, 45));
    mods_guard.finish_at(50);

    assert!(
        rx.recv_timeout(QUIET).is_err(),
        "synthetic modifier release and typing must not release or interrupt HoldToTalk"
    );

    source.handle_input(key_up(kc::RIGHT_CONTROL, 200));
    assert_eq!(
        recv_shortcut(&rx),
        ("dictate".to_owned(), ShortcutState::Released)
    );

    let paste_guard = suppression.guard([kc::LEFT_CONTROL, char_kc('v')]);
    assert_eq!(
        source.handle_input(key_down(kc::ESCAPE, 220)),
        Disposition::Swallow
    );
    assert_eq!(
        recv_shortcut(&rx),
        ("cancel-dictation".to_owned(), ShortcutState::Pressed)
    );
    source.handle_input(key_up(kc::ESCAPE, 230));
    assert_eq!(
        recv_shortcut(&rx),
        ("cancel-dictation".to_owned(), ShortcutState::Released)
    );
    paste_guard.finish_at(240);
}

#[cfg(target_os = "linux")]
mod live {
    use std::env;
    use std::process::Command;
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    use dictation_api::{HotkeySource, TextInjector};
    use dictation_types::{
        HotkeyBinding, HotkeyNotice, HotkeyTriggerMode, InsertMethod, KeyCode, ModifierKey,
        ShortcutId, ShortcutState,
    };
    use platform_linux::x11::keys::keycode_of;
    use platform_linux::{PlatformConfig, X11HotkeySource, X11TextInjector};
    use x11rb::connection::Connection;
    use x11rb::protocol::Event;
    use x11rb::protocol::xproto::{self, ConnectionExt as _};
    use x11rb::rust_connection::RustConnection;

    const ARRIVES: Duration = Duration::from_secs(5);
    const QUIET: Duration = Duration::from_millis(350);

    fn require_live_display() -> String {
        let enabled = env::var("VOICEDECK_X11_LIVE_TEST")
            .ok()
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
        assert!(
            enabled,
            "set VOICEDECK_X11_LIVE_TEST=1 when running ignored live X11 suppression tests"
        );
        env::var("DISPLAY")
            .ok()
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
            .expect("DISPLAY must be set when running ignored live X11 suppression tests")
    }

    fn xdotool(display: &str, args: &[&str]) {
        let status = Command::new("xdotool")
            .env("DISPLAY", display)
            .args(args)
            .status()
            .expect("xdotool must be installed to run live X11 tests");
        assert!(status.success(), "xdotool {args:?} failed with {status}");
    }

    fn recv_shortcut(rx: &mpsc::Receiver<HotkeyNotice>) -> (String, ShortcutState) {
        match rx.recv_timeout(ARRIVES).expect("expected shortcut notice") {
            HotkeyNotice::Shortcut(ev) => (ev.binding_id.as_str().to_owned(), ev.state),
            HotkeyNotice::WatchingStopped => panic!("unexpected WatchingStopped"),
        }
    }

    #[test]
    #[ignore = "requires X11 display (e.g. Xvfb), set VOICEDECK_X11_LIVE_TEST=1"]
    fn live_x11_injector_keys_do_not_trigger_or_interrupt_hotkey_source() {
        let display = require_live_display();
        let config = PlatformConfig::bundled().unwrap();
        let source = X11HotkeySource::for_display(display.clone(), config.x11).unwrap();
        let injector = X11TextInjector::for_display(
            display.clone(),
            config.insertion.clone(),
            dictation_types::PasteShortcut::Standard,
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
            .insert("hello", InsertMethod::PasteKeepingText)
            .unwrap();
        assert!(
            rx.recv_timeout(QUIET).is_err(),
            "synthetic Ctrl+V paste must not trigger bound LeftControl shortcut"
        );

        thread::sleep(Duration::from_millis(
            config.x11.synthetic_key_suppression_ms + 50,
        ));
        xdotool(&display, &["key", "Control_L"]);
        assert_eq!(
            recv_shortcut(&rx),
            ("lone-ctrl".to_owned(), ShortcutState::Pressed)
        );
        assert_eq!(
            recv_shortcut(&rx),
            ("lone-ctrl".to_owned(), ShortcutState::Released)
        );

        xdotool(&display, &["keydown", "Alt_L"]);
        assert_eq!(
            recv_shortcut(&rx),
            ("hold-alt".to_owned(), ShortcutState::Pressed)
        );

        injector
            .insert("hi", InsertMethod::SimulatedTyping)
            .unwrap();
        injector.replace_pending("hi", "hello").unwrap();
        assert!(
            rx.recv_timeout(QUIET).is_err(),
            "live typing while holding LeftAlt must not release or interrupt HoldToTalk"
        );

        thread::sleep(Duration::from_millis(
            config.x11.synthetic_key_suppression_ms + 50,
        ));
        xdotool(&display, &["keyup", "Alt_L"]);
        assert_eq!(
            recv_shortcut(&rx),
            ("hold-alt".to_owned(), ShortcutState::Released)
        );

        source.stop_listening().unwrap();
    }

    fn focused_text_window(display: &str) -> (RustConnection, xproto::Window) {
        let (conn, screen_num) = RustConnection::connect(Some(display)).unwrap();
        let root = conn.setup().roots[screen_num].root;
        let win = conn.generate_id().unwrap();
        conn.create_window(
            x11rb::COPY_FROM_PARENT as u8,
            win,
            root,
            0,
            0,
            240,
            120,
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

    fn drain_key_presses(conn: &RustConnection) -> Vec<u8> {
        let _ = conn.get_input_focus().unwrap().reply();
        let mut keys = Vec::new();
        while let Ok(Some(ev)) = conn.poll_for_event() {
            if let Event::KeyPress(kp) = ev {
                keys.push(kp.detail);
            }
        }
        keys
    }

    #[test]
    #[ignore = "requires X11 display (e.g. Xvfb), set VOICEDECK_X11_LIVE_TEST=1"]
    fn live_x11_hotkey_triggers_insertion_into_focused_window_without_self_triggering() {
        let display = require_live_display();
        let (probe_conn, _probe_win) = focused_text_window(&display);
        let config = PlatformConfig::bundled().unwrap();
        let source = X11HotkeySource::for_display(display.clone(), config.x11).unwrap();
        let injector = X11TextInjector::for_display(
            display.clone(),
            config.insertion.clone(),
            dictation_types::PasteShortcut::Standard,
        )
        .unwrap();

        source
            .register(HotkeyBinding::standalone_modifier(
                ShortcutId::new("dictate"),
                ModifierKey::LeftAlt,
                HotkeyTriggerMode::ToggleOnPress,
            ))
            .unwrap();
        source
            .register(HotkeyBinding::standalone_modifier(
                ShortcutId::new("lone-ctrl"),
                ModifierKey::LeftControl,
                HotkeyTriggerMode::ToggleOnPress,
            ))
            .unwrap();

        let (tx, rx) = mpsc::channel();
        source
            .listen(Box::new(move |notice| {
                let _ = tx.send(notice);
            }))
            .unwrap();
        let _ = drain_key_presses(&probe_conn);

        xdotool(&display, &["key", "Alt_L"]);
        assert_eq!(
            recv_shortcut(&rx),
            ("dictate".to_owned(), ShortcutState::Pressed)
        );
        assert_eq!(
            recv_shortcut(&rx),
            ("dictate".to_owned(), ShortcutState::Released)
        );
        thread::sleep(Duration::from_millis(50));
        let _ = drain_key_presses(&probe_conn);

        injector
            .insert("hi", InsertMethod::SimulatedTyping)
            .unwrap();
        thread::sleep(Duration::from_millis(80));
        let received = drain_key_presses(&probe_conn);
        let h_kc = keycode_of(&KeyCode::Character('h')).unwrap();
        let i_kc = keycode_of(&KeyCode::Character('i')).unwrap();
        assert_eq!(
            received,
            vec![h_kc, i_kc],
            "focused X11 window must receive inserted characters"
        );
        assert!(
            rx.recv_timeout(QUIET).is_err(),
            "inserted keystrokes must not re-trigger shortcuts"
        );

        source.stop_listening().unwrap();
    }
}
