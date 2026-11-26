#![cfg(target_os = "linux")]

//! End-to-end tests for `WaylandHotkeySource` against a mock `GlobalShortcuts` desktop portal
//! running over a real D-Bus session bus.

mod wayland_live_support;

use std::collections::HashMap;
use std::sync::mpsc::channel;
use std::time::Duration;

use dictation_api::HotkeySource;
use dictation_types::{
    ErrorKind, HotkeyBinding, HotkeyNotice, HotkeyTriggerMode, KeyCode, ModifierKey,
    PermissionKind, ShortcutId, ShortcutState,
};
use platform_linux::WaylandHotkeySource;
use wayland_live_support::mock_shortcuts_portal::{
    RecordedShortcutBind, RunningShortcutsPortal, ShortcutsState,
};
use wayland_live_support::{TestSessionBus, fast_wayland_tuning};

const ARRIVES: Duration = Duration::from_secs(5);
const NOTHING: Duration = Duration::from_millis(100);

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
fn missing_portal_service_returns_unsupported() {
    let bus = TestSessionBus::start();
    let missing_dest = bus.unique_destination("MissingShortcuts");
    let err = WaylandHotkeySource::for_portal(
        Some(bus.address().to_owned()),
        missing_dest,
        fast_wayland_tuning(),
    )
    .err()
    .expect("absent portal service must return Unsupported");
    assert_eq!(err.kind, ErrorKind::Unsupported);
}

#[test]
fn registers_binds_receives_activated_deactivated_and_closes_session() {
    let bus = TestSessionBus::start();
    let dest = bus.unique_destination("ShortcutsBasic");
    let mut descriptions = HashMap::new();
    descriptions.insert("talk".to_owned(), "Ctrl+Alt+Space".to_owned());
    let portal = RunningShortcutsPortal::start(
        bus.address(),
        &dest,
        ShortcutsState {
            version: 1,
            bind_response_code: 0,
            bind_descriptions: descriptions,
            ..Default::default()
        },
    );

    let source = WaylandHotkeySource::for_portal(
        Some(bus.address().to_owned()),
        &dest,
        fast_wayland_tuning(),
    )
    .unwrap();
    source.set_shortcut_description(|id| format!("localized:{}", id.as_str()));
    source.register(ctrl_alt_space("talk")).unwrap();

    assert!(portal.state.lock().unwrap().sessions_created.is_empty());

    let (tx, rx) = channel();
    source
        .listen(Box::new(move |notice| {
            let _ = tx.send(notice);
        }))
        .unwrap();
    assert!(source.is_listening());

    let session = {
        let st = portal.state.lock().unwrap();
        assert_eq!(st.sessions_created.len(), 1);
        assert_eq!(st.bind_calls.len(), 1);
        assert_eq!(
            st.bind_calls[0],
            vec![RecordedShortcutBind {
                id: "talk".to_owned(),
                description: Some("localized:talk".to_owned()),
                preferred_trigger: Some("CTRL+ALT+space".to_owned()),
            }]
        );
        st.sessions_created[0].clone()
    };

    let info = source.portal_shortcuts();
    assert_eq!(info.len(), 1);
    assert_eq!(info[0].preferred_trigger, "CTRL+ALT+space");
    assert_eq!(
        info[0].trigger_description.as_deref(),
        Some("Ctrl+Alt+Space")
    );
    assert!(info[0].active_in_portal);

    portal.emit_activated(&session, "talk", 100);
    portal.emit_deactivated(&session, "talk", 250);

    assert_eq!(
        notice_state(&rx.recv_timeout(ARRIVES).unwrap()),
        Some(("talk".to_owned(), ShortcutState::Pressed))
    );
    assert_eq!(
        notice_state(&rx.recv_timeout(ARRIVES).unwrap()),
        Some(("talk".to_owned(), ShortcutState::Released))
    );
    assert!(rx.recv_timeout(NOTHING).is_err());

    source.stop_listening().unwrap();
    assert!(!source.is_listening());
    let closed = portal
        .state
        .lock()
        .unwrap()
        .sessions_closed
        .lock()
        .unwrap()
        .clone();
    assert_eq!(closed, vec![session]);
}

#[test]
fn shortcuts_changed_rebinds_and_clears_over_real_dbus_signals() {
    let bus = TestSessionBus::start();
    let dest = bus.unique_destination("ShortcutsChanged");
    let portal = RunningShortcutsPortal::start(
        bus.address(),
        &dest,
        ShortcutsState {
            version: 2,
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
    source.register(ctrl_alt_space("talk")).unwrap();

    let (tx, rx) = channel();
    source
        .listen(Box::new(move |notice| {
            let _ = tx.send(notice);
        }))
        .unwrap();

    let session = portal.state.lock().unwrap().sessions_created[0].clone();

    portal.emit_activated(&session, "talk", 10);
    assert_eq!(
        notice_state(&rx.recv_timeout(ARRIVES).unwrap()),
        Some(("talk".to_owned(), ShortcutState::Pressed))
    );

    portal.emit_shortcuts_changed(&session, &[("talk", "Super+D")]);
    assert_eq!(
        notice_state(&rx.recv_timeout(ARRIVES).unwrap()),
        Some(("talk".to_owned(), ShortcutState::Interrupted))
    );
    assert_eq!(
        source.portal_shortcuts()[0].trigger_description.as_deref(),
        Some("Super+D")
    );

    portal.emit_activated(&session, "talk", 20);
    portal.emit_deactivated(&session, "talk", 30);
    assert_eq!(
        notice_state(&rx.recv_timeout(ARRIVES).unwrap()),
        Some(("talk".to_owned(), ShortcutState::Pressed))
    );
    assert_eq!(
        notice_state(&rx.recv_timeout(ARRIVES).unwrap()),
        Some(("talk".to_owned(), ShortcutState::Released))
    );

    portal.emit_shortcuts_changed(&session, &[("talk", "")]);
    std::thread::sleep(Duration::from_millis(50));
    assert!(!source.portal_shortcuts()[0].active_in_portal);
    portal.emit_activated(&session, "talk", 40);
    assert!(rx.recv_timeout(NOTHING).is_err());

    source.stop_listening().unwrap();
}

#[test]
fn denied_bind_authorization_fails_listen_with_portal_permission_denied() {
    let bus = TestSessionBus::start();
    let dest = bus.unique_destination("ShortcutsDenied");
    let portal = RunningShortcutsPortal::start(
        bus.address(),
        &dest,
        ShortcutsState {
            version: 1,
            bind_response_code: 1,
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

    let (tx, rx) = channel();
    let err = source
        .listen(Box::new(move |notice| {
            let _ = tx.send(notice);
        }))
        .unwrap_err();
    assert_eq!(
        err.kind,
        ErrorKind::PermissionDenied(Some(PermissionKind::PortalGlobalShortcuts))
    );
    assert!(!source.is_listening());
    assert!(rx.recv_timeout(NOTHING).is_err());
    assert_eq!(
        portal
            .state
            .lock()
            .unwrap()
            .sessions_closed
            .lock()
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn rejected_binding_during_listening_preserves_session_while_valid_changes_rebind() {
    let bus = TestSessionBus::start();
    let dest = bus.unique_destination("ShortcutsRebind");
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
    source.register(ctrl_alt_space("talk")).unwrap();
    let (tx, rx) = channel();
    source
        .listen(Box::new(move |notice| {
            let _ = tx.send(notice);
        }))
        .unwrap();

    let escape = HotkeyBinding::combination(
        id("cancel-dictation"),
        vec![],
        KeyCode::Escape,
        HotkeyTriggerMode::ToggleOnPress,
    );
    assert_eq!(
        source.register(escape).unwrap_err().kind,
        ErrorKind::Validation
    );
    assert_eq!(portal.state.lock().unwrap().sessions_created.len(), 1);

    source.register(super_d("mode2")).unwrap();
    let second_session = {
        let st = portal.state.lock().unwrap();
        assert_eq!(st.sessions_created.len(), 2);
        assert_eq!(st.bind_calls.len(), 2);
        assert_eq!(st.bind_calls[1].len(), 2);
        assert_eq!(
            st.bind_calls[1][1].preferred_trigger.as_deref(),
            Some("LOGO+d")
        );
        st.sessions_created[1].clone()
    };

    portal.emit_activated(&second_session, "mode2", 10);
    assert_eq!(
        notice_state(&rx.recv_timeout(ARRIVES).unwrap()),
        Some(("mode2".to_owned(), ShortcutState::Pressed))
    );

    portal.emit_session_closed(&second_session);
    assert_eq!(
        notice_state(&rx.recv_timeout(ARRIVES).unwrap()),
        Some(("mode2".to_owned(), ShortcutState::Interrupted))
    );
    assert_eq!(
        rx.recv_timeout(ARRIVES).unwrap(),
        HotkeyNotice::WatchingStopped
    );
    assert!(!source.is_listening());

    source.clear().unwrap();
    source.register(super_d("mode2")).unwrap();
    let (recovered_tx, recovered_rx) = channel();
    source
        .listen(Box::new(move |notice| {
            let _ = recovered_tx.send(notice);
        }))
        .unwrap();
    assert!(source.is_listening());
    let third_session = {
        let st = portal.state.lock().unwrap();
        assert_eq!(st.sessions_created.len(), 3);
        st.sessions_created[2].clone()
    };
    portal.emit_activated(&third_session, "mode2", 20);
    assert_eq!(
        notice_state(&recovered_rx.recv_timeout(ARRIVES).unwrap()),
        Some(("mode2".to_owned(), ShortcutState::Pressed))
    );
}
