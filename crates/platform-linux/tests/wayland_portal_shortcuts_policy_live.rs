#![cfg(target_os = "linux")]

//! Integration tests for Wayland `GlobalShortcuts` portal error classification and caller-supplied
//! shortcut descriptions over a real D-Bus session bus.

mod wayland_live_support;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::channel;
use std::time::Duration;

use dictation_api::HotkeySource;
use dictation_types::{
    ErrorKind, HotkeyBinding, HotkeyNotice, HotkeyTriggerMode, KeyCode, ModifierKey,
    PermissionKind, ShortcutId, ShortcutState,
};
use platform_linux::WaylandHotkeySource;
use wayland_live_support::mock_shortcuts_portal::{RunningShortcutsPortal, ShortcutsState};
use wayland_live_support::{TestSessionBus, fast_wayland_tuning};

const ARRIVES: Duration = Duration::from_secs(5);

fn id(name: &str) -> ShortcutId {
    ShortcutId::new(name)
}

fn ctrl_alt_space(name: &str) -> HotkeyBinding {
    HotkeyBinding::combination(
        id(name),
        vec![ModifierKey::LeftControl, ModifierKey::LeftAlt],
        KeyCode::Space,
        HotkeyTriggerMode::HoldToTalk,
    )
}

fn super_d(name: &str) -> HotkeyBinding {
    HotkeyBinding::combination(
        id(name),
        vec![ModifierKey::LeftMeta],
        KeyCode::Character('d'),
        HotkeyTriggerMode::ToggleOnPress,
    )
}

fn notice_state(notice: &HotkeyNotice) -> Option<(String, ShortcutState)> {
    match notice {
        HotkeyNotice::Shortcut(ev) => Some((ev.binding_id.as_str().to_owned(), ev.state)),
        HotkeyNotice::WatchingStopped => None,
    }
}

#[test]
fn portal_call_errors_report_hotkey_error_so_recovery_can_continue() {
    let bus = TestSessionBus::start();
    let dest = bus.unique_destination("ShortcutsCallErrors");
    let portal = RunningShortcutsPortal::start(
        bus.address(),
        &dest,
        ShortcutsState {
            version: 1,
            bind_shortcuts_error: Some(zbus::fdo::Error::InvalidArgs(
                "invalid shortcut arguments".to_owned(),
            )),
            ..Default::default()
        },
    );

    let source = WaylandHotkeySource::for_portal(
        Some(bus.address().to_owned()),
        &dest,
        fast_wayland_tuning(),
    )
    .unwrap();
    source.register(ctrl_alt_space("talk")).unwrap();

    let err = source.listen(Box::new(|_| {})).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Hotkey, "{err}");

    {
        let mut st = portal.state.lock().unwrap();
        st.bind_shortcuts_error = None;
        st.create_session_error = Some(zbus::fdo::Error::InvalidArgs(
            "invalid session options".to_owned(),
        ));
    }
    let err = source.listen(Box::new(|_| {})).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Hotkey, "{err}");

    portal.state.lock().unwrap().create_session_error = Some(zbus::fdo::Error::AccessDenied(
        "portal denied access".to_owned(),
    ));
    let err = source.listen(Box::new(|_| {})).unwrap_err();
    assert_eq!(
        err.kind,
        ErrorKind::PermissionDenied(Some(PermissionKind::PortalGlobalShortcuts)),
        "{err}"
    );

    drop(portal);
    let err = source.listen(Box::new(|_| {})).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Hotkey, "{err}");

    let restarted = RunningShortcutsPortal::start(
        bus.address(),
        &dest,
        ShortcutsState {
            version: 1,
            bind_response_code: 0,
            ..Default::default()
        },
    );
    let (tx, rx) = channel();
    source
        .listen(Box::new(move |notice| {
            let _ = tx.send(notice);
        }))
        .unwrap();
    let session = restarted.state.lock().unwrap().sessions_created[0].clone();
    restarted.emit_activated(&session, "talk", 10);
    assert_eq!(
        notice_state(&rx.recv_timeout(ARRIVES).unwrap()),
        Some(("talk".to_owned(), ShortcutState::Pressed))
    );
    source.stop_listening().unwrap();
}

#[test]
fn bind_shortcuts_uses_caller_descriptions_and_never_hardcodes_english() {
    let bus = TestSessionBus::start();
    let dest = bus.unique_destination("ShortcutsDescriptions");
    let portal = RunningShortcutsPortal::start(
        bus.address(),
        &dest,
        ShortcutsState {
            version: 1,
            bind_response_code: 0,
            ..Default::default()
        },
    );

    let source = WaylandHotkeySource::for_portal(
        Some(bus.address().to_owned()),
        &dest,
        fast_wayland_tuning(),
    )
    .unwrap();
    source.register(ctrl_alt_space("dictate")).unwrap();
    source.listen(Box::new(|_| {})).unwrap();

    assert_eq!(
        portal.state.lock().unwrap().bind_calls[0][0]
            .description
            .as_deref(),
        Some("dictate"),
        "platform layer must not send hardcoded English description when caller sets none"
    );

    let locale_index = Arc::new(AtomicUsize::new(0));
    let locale_for_cb = Arc::clone(&locale_index);
    source.set_shortcut_description(move |id| {
        match (locale_for_cb.load(Ordering::Acquire), id.as_str()) {
            (0, "dictate") => "Locale-A Dictate".to_owned(),
            (0, "translate") => "Locale-A Translate".to_owned(),
            (1, "dictate") => "Locale-B Dictate".to_owned(),
            (1, "translate") => "Locale-B Translate".to_owned(),
            _ => "   ".to_owned(),
        }
    });
    source.register(super_d("translate")).unwrap();
    source
        .register(HotkeyBinding::combination(
            id("custom"),
            vec![ModifierKey::LeftControl, ModifierKey::LeftShift],
            KeyCode::Character('k'),
            HotkeyTriggerMode::ToggleOnPress,
        ))
        .unwrap();

    {
        let st = portal.state.lock().unwrap();
        let latest = st.bind_calls.last().unwrap();
        assert_eq!(latest.len(), 3);
        assert_eq!(latest[0].description.as_deref(), Some("Locale-A Dictate"));
        assert_eq!(latest[1].description.as_deref(), Some("Locale-A Translate"));
        assert_eq!(latest[2].description.as_deref(), Some("custom"));
    }

    locale_index.store(1, Ordering::Release);
    source.unregister(&id("custom")).unwrap();
    {
        let st = portal.state.lock().unwrap();
        let latest = st.bind_calls.last().unwrap();
        assert_eq!(latest.len(), 2);
        assert_eq!(latest[0].description.as_deref(), Some("Locale-B Dictate"));
        assert_eq!(latest[1].description.as_deref(), Some("Locale-B Translate"));
    }
    source.stop_listening().unwrap();
}
