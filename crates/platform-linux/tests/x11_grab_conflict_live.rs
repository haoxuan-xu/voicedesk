#![cfg(target_os = "linux")]

//! Live X11 integration tests verifying passive grab conflict handling (`BadAccess`) against an
//! ephemeral `Xvfb` server and a competing X11 client.

mod x11_live_support;

use std::env;
use std::process::Command;
use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::Duration;

use dictation_api::HotkeySource;
use dictation_types::{
    ErrorKind, HotkeyBinding, HotkeyNotice, HotkeyTriggerMode, KeyCode, ModifierKey, ShortcutId,
    ShortcutState,
};
use platform_linux::x11::keys::{button, kc, keycode_of};
use platform_linux::{PlatformConfig, X11HotkeySource};
use x11_live_support::{EphemeralXvfb, spawn_ephemeral_xvfb};
use x11rb::connection::Connection;
use x11rb::errors::ReplyError;
use x11rb::protocol::xproto::{self, ConnectionExt as _};
use x11rb::rust_connection::RustConnection;

const ARRIVES: Duration = Duration::from_secs(5);
const QUIET: Duration = Duration::from_millis(250);

fn require_live_xvfb() -> EphemeralXvfb {
    let enabled = env::var("VOICEDECK_X11_LIVE_TEST")
        .ok()
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
    assert!(
        enabled,
        "set VOICEDECK_X11_LIVE_TEST=1 when running ignored live X11 grab conflict tests"
    );
    spawn_ephemeral_xvfb().expect("Xvfb must be installed to run live X11 grab conflict tests")
}

fn connect_root(display: &str) -> (RustConnection, xproto::Window) {
    let (conn, screen_num) = RustConnection::connect(Some(display)).unwrap();
    let root = conn.setup().roots[screen_num].root;
    (conn, root)
}

fn sync_x11(conn: &RustConnection) {
    conn.flush().unwrap();
    let _ = conn.get_input_focus().unwrap().reply().unwrap();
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

fn grab_key_checked(
    conn: &RustConnection,
    root: xproto::Window,
    keycode: u8,
    mods: xproto::ModMask,
) -> Result<(), ReplyError> {
    let cookie = conn
        .grab_key(
            false,
            root,
            mods,
            keycode,
            xproto::GrabMode::ASYNC,
            xproto::GrabMode::ASYNC,
        )
        .unwrap();
    conn.flush().unwrap();
    cookie.check()
}

fn ctrl_space(name: &str) -> HotkeyBinding {
    HotkeyBinding::combination(
        ShortcutId::new(name),
        vec![ModifierKey::LeftControl],
        KeyCode::Space,
        HotkeyTriggerMode::HoldToTalk,
    )
}

fn alt_d(name: &str) -> HotkeyBinding {
    HotkeyBinding::combination(
        ShortcutId::new(name),
        vec![ModifierKey::LeftAlt],
        KeyCode::Character('d'),
        HotkeyTriggerMode::ToggleOnPress,
    )
}

#[test]
#[ignore = "requires Xvfb, set VOICEDECK_X11_LIVE_TEST=1"]
fn register_fails_with_hotkey_error_when_key_grab_is_held_by_another_client() {
    let xvfb = require_live_xvfb();
    let (rival, root) = connect_root(xvfb.display());

    grab_key_checked(&rival, root, kc::SPACE, xproto::ModMask::CONTROL).unwrap();
    sync_x11(&rival);

    let tuning = PlatformConfig::bundled().unwrap().x11;
    let source = X11HotkeySource::for_display(xvfb.display(), tuning).unwrap();
    source.register(alt_d("alt")).unwrap();
    source.listen(Box::new(|_| {})).unwrap();
    assert!(source.is_listening());

    let err = source
        .register(ctrl_space("talk"))
        .expect_err("registering a grabbed key combination must fail");
    assert_eq!(err.kind, ErrorKind::Hotkey, "{err}");

    assert!(source.is_listening());
    let bindings = source.list_bindings().unwrap();
    assert_eq!(bindings.len(), 1);
    assert_eq!(bindings[0].id, ShortcutId::new("alt"));

    grab_key_checked(
        &rival,
        root,
        kc::SPACE,
        xproto::ModMask::CONTROL | xproto::ModMask::LOCK,
    )
    .expect("failed registration must not leave partial lock-variant grabs behind");
    rival
        .ungrab_key(
            kc::SPACE,
            root,
            xproto::ModMask::CONTROL | xproto::ModMask::LOCK,
        )
        .unwrap();
    sync_x11(&rival);

    source
        .register(HotkeyBinding::combination(
            ShortcutId::new("other"),
            vec![ModifierKey::LeftControl],
            KeyCode::Character('f'),
            HotkeyTriggerMode::ToggleOnPress,
        ))
        .unwrap();
    assert_eq!(source.list_bindings().unwrap().len(), 2);

    rival
        .ungrab_key(kc::SPACE, root, xproto::ModMask::CONTROL)
        .unwrap();
    sync_x11(&rival);
    source.register(ctrl_space("talk")).unwrap();
    assert_eq!(source.list_bindings().unwrap().len(), 3);

    source.stop_listening().unwrap();
}

#[test]
#[ignore = "requires Xvfb, set VOICEDECK_X11_LIVE_TEST=1"]
fn startup_conflict_reports_error_while_remaining_dictation_shortcuts_keep_working() {
    let xvfb = require_live_xvfb();
    let (rival, root) = connect_root(xvfb.display());
    let (probe, probe_root) = connect_root(xvfb.display());

    let conflict_mods = xproto::ModMask::CONTROL | xproto::ModMask::LOCK;
    grab_key_checked(&rival, root, kc::SPACE, conflict_mods).unwrap();
    sync_x11(&rival);

    let tuning = PlatformConfig::bundled().unwrap().x11;
    let source = X11HotkeySource::for_display(xvfb.display(), tuning).unwrap();
    let dictate = HotkeyBinding::standalone_modifier(
        ShortcutId::new("dictate"),
        ModifierKey::LeftAlt,
        HotkeyTriggerMode::HoldToTalk,
    );
    let ok_combo = alt_d("ok-combo");
    source.register(dictate.clone()).unwrap();
    source.register(ok_combo.clone()).unwrap();
    source.register(ctrl_space("translate")).unwrap();

    let (tx, rx) = channel();
    let err = source
        .listen(Box::new(move |notice| {
            let _ = tx.send(notice);
        }))
        .expect_err("startup with a conflicting grab must report a Hotkey error");
    assert_eq!(err.kind, ErrorKind::Hotkey, "{err}");

    assert!(source.is_listening());
    assert_eq!(source.list_bindings().unwrap(), vec![dictate, ok_combo]);

    let d_keycode = keycode_of(&KeyCode::Character('d')).unwrap();
    let held = grab_key_checked(&probe, probe_root, d_keycode, xproto::ModMask::M1)
        .expect_err("non-conflicting Alt+D must remain grabbed after startup conflict");
    assert!(matches!(
        held,
        ReplyError::X11Error(err) if err.error_kind == x11rb::protocol::ErrorKind::Access
    ));
    grab_key_checked(&rival, root, kc::SPACE, xproto::ModMask::CONTROL)
        .expect("rejected startup binding must not leave partial key grabs behind");

    xdotool(xvfb.display(), &["key", "Alt_L"]);
    assert_eq!(
        recv_shortcut(&rx),
        ("dictate".to_owned(), ShortcutState::Pressed)
    );
    assert_eq!(
        recv_shortcut(&rx),
        ("dictate".to_owned(), ShortcutState::Released)
    );
    xdotool(
        xvfb.display(),
        &["keydown", "Control_L", "key", "space", "keyup", "Control_L"],
    );
    assert!(
        rx.recv_timeout(QUIET).is_err(),
        "dropped conflicting shortcut must not trigger"
    );

    source.stop_listening().unwrap();
}

#[test]
#[ignore = "requires Xvfb, set VOICEDECK_X11_LIVE_TEST=1"]
fn register_fails_with_hotkey_error_when_mouse_button_grab_is_held_by_another_client() {
    let xvfb = require_live_xvfb();
    let (rival, root) = connect_root(xvfb.display());

    let cookie = rival
        .grab_button(
            false,
            root,
            xproto::EventMask::BUTTON_PRESS | xproto::EventMask::BUTTON_RELEASE,
            xproto::GrabMode::ASYNC,
            xproto::GrabMode::ASYNC,
            x11rb::NONE,
            x11rb::NONE,
            xproto::ButtonIndex::from(button::SIDE_BACK),
            xproto::ModMask::default(),
        )
        .unwrap();
    rival.flush().unwrap();
    cookie.check().unwrap();
    sync_x11(&rival);

    let tuning = PlatformConfig::bundled().unwrap().x11;
    let source = X11HotkeySource::for_display(xvfb.display(), tuning).unwrap();
    source.listen(Box::new(|_| {})).unwrap();

    let err = source
        .register(HotkeyBinding::standalone_modifier(
            ShortcutId::new("side"),
            ModifierKey::MouseSideBack,
            HotkeyTriggerMode::HoldToTalk,
        ))
        .expect_err("registering an already grabbed mouse side button must fail");
    assert_eq!(err.kind, ErrorKind::Hotkey, "{err}");
    assert!(source.is_listening());
    assert!(source.list_bindings().unwrap().is_empty());

    source.stop_listening().unwrap();
}

#[test]
#[ignore = "requires Xvfb, set VOICEDECK_X11_LIVE_TEST=1"]
fn replacing_existing_binding_with_conflicting_keys_keeps_previous_binding_and_grabs() {
    let xvfb = require_live_xvfb();
    let (rival, root) = connect_root(xvfb.display());
    let (probe, probe_root) = connect_root(xvfb.display());

    let tuning = PlatformConfig::bundled().unwrap().x11;
    let source = X11HotkeySource::for_display(xvfb.display(), tuning).unwrap();
    source.register(alt_d("talk")).unwrap();
    source.listen(Box::new(|_| {})).unwrap();

    let d_keycode = keycode_of(&KeyCode::Character('d')).unwrap();
    let probe_err = grab_key_checked(&probe, probe_root, d_keycode, xproto::ModMask::M1)
        .expect_err("Alt+D must be actively grabbed by VoiceDeck");
    assert!(matches!(
        probe_err,
        ReplyError::X11Error(err) if err.error_kind == x11rb::protocol::ErrorKind::Access
    ));

    grab_key_checked(&rival, root, kc::SPACE, xproto::ModMask::CONTROL).unwrap();
    sync_x11(&rival);

    let err = source
        .register(ctrl_space("talk"))
        .expect_err("replacing with a conflicting combination must fail");
    assert_eq!(err.kind, ErrorKind::Hotkey, "{err}");

    let bindings = source.list_bindings().unwrap();
    assert_eq!(bindings, vec![alt_d("talk")]);
    let still_held = grab_key_checked(&probe, probe_root, d_keycode, xproto::ModMask::M1)
        .expect_err("previous Alt+D grab must stay intact after failed replacement");
    assert!(matches!(
        still_held,
        ReplyError::X11Error(err) if err.error_kind == x11rb::protocol::ErrorKind::Access
    ));

    source.stop_listening().unwrap();
}

#[test]
#[ignore = "requires Xvfb, set VOICEDECK_X11_LIVE_TEST=1"]
fn mapping_notify_refreshes_non_conflicting_grabs_despite_one_conflicting_binding() {
    let xvfb = require_live_xvfb();
    let (rival, root) = connect_root(xvfb.display());
    let (probe, probe_root) = connect_root(xvfb.display());

    let tuning = PlatformConfig::bundled().unwrap().x11;
    let source = X11HotkeySource::for_display(xvfb.display(), tuning).unwrap();
    source.register(alt_d("alt-d")).unwrap();
    source
        .register(HotkeyBinding::combination(
            ShortcutId::new("alt-f"),
            vec![ModifierKey::LeftAlt],
            KeyCode::Character('f'),
            HotkeyTriggerMode::ToggleOnPress,
        ))
        .unwrap();
    source.listen(Box::new(|_| {})).unwrap();

    let d_keycode = keycode_of(&KeyCode::Character('d')).unwrap();
    let f_keycode = keycode_of(&KeyCode::Character('f')).unwrap();
    grab_key_checked(&rival, root, d_keycode, xproto::ModMask::M3).unwrap();
    sync_x11(&rival);

    let reply = rival.get_modifier_mapping().unwrap().reply().unwrap();
    let kpm = usize::from(reply.keycodes_per_modifier());
    let mut table = reply.keycodes.clone();
    for slot in &mut table[3 * kpm..4 * kpm] {
        if *slot == kc::LEFT_ALT {
            *slot = 0;
        }
    }
    let mod3_row = &mut table[5 * kpm..6 * kpm];
    if let Some(empty) = mod3_row.iter_mut().find(|slot| **slot == 0) {
        *empty = kc::LEFT_ALT;
    } else {
        mod3_row[0] = kc::LEFT_ALT;
    }
    let status = rival
        .set_modifier_mapping(&table)
        .unwrap()
        .reply()
        .unwrap()
        .status;
    assert_eq!(status, xproto::MappingStatus::SUCCESS);
    sync_x11(&rival);

    thread::sleep(Duration::from_millis(250));
    let f_grab_err = grab_key_checked(&probe, probe_root, f_keycode, xproto::ModMask::M3)
        .expect_err(
            "MappingNotify must still update non-conflicting Alt+F to Mod3 when Alt+D conflicts",
        );
    assert!(matches!(
        f_grab_err,
        ReplyError::X11Error(err) if err.error_kind == x11rb::protocol::ErrorKind::Access
    ));
    assert!(source.is_listening());

    source.stop_listening().unwrap();
}
