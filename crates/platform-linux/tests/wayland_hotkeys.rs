//! Lifecycle, delivery thread, `ShortcutsChanged` and interruption checks for
//! `WaylandHotkeySource`. Uses `unwatched()` so these run deterministically on every OS.

use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex, Weak};
use std::thread::{self, ThreadId};
use std::time::Duration;

use dictation_api::{HotkeySource, ShortcutListener};
use dictation_types::{
    ErrorKind, HotkeyBinding, HotkeyNotice, HotkeyTriggerMode, KeyCode, ModifierKey, ShortcutId,
    ShortcutState,
};
use platform_linux::WaylandHotkeySource;
use platform_linux::wayland::PortalShortcutUpdate;

const ARRIVES: Duration = Duration::from_secs(5);
const NOTHING: Duration = Duration::from_millis(80);

fn id(name: &str) -> ShortcutId {
    ShortcutId::new(name)
}

fn ctrl_space(name: &str) -> HotkeyBinding {
    HotkeyBinding::combination(
        id(name),
        vec![ModifierKey::LeftControl],
        KeyCode::Space,
        HotkeyTriggerMode::HoldToTalk,
    )
}

fn alt_d(name: &str) -> HotkeyBinding {
    HotkeyBinding::combination(
        id(name),
        vec![ModifierKey::LeftAlt],
        KeyCode::Character('d'),
        HotkeyTriggerMode::ToggleOnPress,
    )
}

fn channel_listener() -> (Receiver<(HotkeyNotice, ThreadId)>, ShortcutListener) {
    let (sender, receiver) = channel();
    (
        receiver,
        Box::new(move |notice| {
            let _ = sender.send((notice, thread::current().id()));
        }),
    )
}

fn state_of(notice: &HotkeyNotice) -> Option<(String, ShortcutState)> {
    match notice {
        HotkeyNotice::Shortcut(event) => Some((event.binding_id.as_str().to_owned(), event.state)),
        HotkeyNotice::WatchingStopped => None,
    }
}

#[test]
fn registration_rejects_duplicates_across_sided_modifiers_and_lists_bindings() {
    let source = WaylandHotkeySource::unwatched();
    source.register(ctrl_space("talk")).unwrap();

    let same_logical = HotkeyBinding::combination(
        id("other"),
        vec![ModifierKey::RightControl],
        KeyCode::Space,
        HotkeyTriggerMode::ToggleOnPress,
    );
    assert_eq!(
        source.register(same_logical).unwrap_err().kind,
        ErrorKind::AlreadyExists
    );

    let updated_mode = HotkeyBinding::combination(
        id("talk"),
        vec![ModifierKey::RightControl],
        KeyCode::Space,
        HotkeyTriggerMode::ToggleOnPress,
    );
    source.register(updated_mode).unwrap();
    assert_eq!(source.list_bindings().unwrap().len(), 1);
    assert_eq!(
        source.list_bindings().unwrap()[0].trigger_mode,
        HotkeyTriggerMode::ToggleOnPress
    );

    assert!(source.unregister(&id("talk")).unwrap());
    assert!(!source.unregister(&id("talk")).unwrap());
    source.register(alt_d("alt")).unwrap();
    source.clear().unwrap();
    assert!(source.list_bindings().unwrap().is_empty());
}

#[test]
fn activated_and_deactivated_deliver_in_order_and_ignore_unknown_or_duplicate_signals() {
    let source = WaylandHotkeySource::unwatched();
    source.register(ctrl_space("talk")).unwrap();
    source.register(alt_d("second")).unwrap();

    let (heard, listener) = channel_listener();
    source.listen(listener).unwrap();
    assert!(source.is_listening());

    source.handle_activated("unknown", 1);
    source.handle_deactivated("talk", 2);

    source.handle_activated("talk", 10);
    source.handle_activated("talk", 12);
    source.handle_deactivated("talk", 20);

    source.handle_activated("talk", 30);
    source.handle_activated("second", 35);
    source.handle_deactivated("second", 40);

    let received: Vec<_> = (0..5)
        .map(|_| heard.recv_timeout(ARRIVES).unwrap())
        .collect();
    let states: Vec<_> = received.iter().map(|(n, _)| state_of(n)).collect();
    assert_eq!(
        states,
        [
            Some(("talk".to_owned(), ShortcutState::Pressed)),
            Some(("talk".to_owned(), ShortcutState::Released)),
            Some(("talk".to_owned(), ShortcutState::Pressed)),
            Some(("talk".to_owned(), ShortcutState::Interrupted)),
            Some(("second".to_owned(), ShortcutState::Pressed)),
        ]
    );
    let (last, thread_id) = heard.recv_timeout(ARRIVES).unwrap();
    assert_eq!(
        state_of(&last),
        Some(("second".to_owned(), ShortcutState::Released))
    );
    assert_ne!(thread_id, thread::current().id());
    assert!(heard.recv_timeout(NOTHING).is_err());
}

#[test]
fn shortcuts_changed_updates_descriptions_and_interrupts_cleared_or_rebound_active_press() {
    let source = WaylandHotkeySource::unwatched();
    source.register(ctrl_space("talk")).unwrap();
    let (heard, listener) = channel_listener();
    source.listen(listener).unwrap();

    source.handle_shortcuts_changed(&[PortalShortcutUpdate::bound("talk", "Ctrl+Space")], 5);
    let info = source.portal_shortcuts();
    assert_eq!(info.len(), 1);
    assert_eq!(info[0].trigger_description.as_deref(), Some("Ctrl+Space"));
    assert!(info[0].active_in_portal);

    source.handle_activated("talk", 10);
    source.handle_shortcuts_changed(&[PortalShortcutUpdate::bound("talk", "Super+D")], 15);
    source.handle_activated("talk", 20);
    source.handle_deactivated("talk", 30);

    let info = source.portal_shortcuts();
    assert_eq!(info[0].trigger_description.as_deref(), Some("Super+D"));
    assert!(info[0].active_in_portal);

    source.handle_activated("talk", 40);
    source.handle_shortcuts_changed(&[PortalShortcutUpdate::unbound("talk")], 45);
    source.handle_activated("talk", 50);

    let info = source.portal_shortcuts();
    assert_eq!(info[0].trigger_description, None);
    assert!(!info[0].active_in_portal);

    let states: Vec<_> = (0..6)
        .map(|_| state_of(&heard.recv_timeout(ARRIVES).unwrap().0))
        .collect();
    assert_eq!(
        states,
        [
            Some(("talk".to_owned(), ShortcutState::Pressed)),
            Some(("talk".to_owned(), ShortcutState::Interrupted)),
            Some(("talk".to_owned(), ShortcutState::Pressed)),
            Some(("talk".to_owned(), ShortcutState::Released)),
            Some(("talk".to_owned(), ShortcutState::Pressed)),
            Some(("talk".to_owned(), ShortcutState::Interrupted)),
        ]
    );
    assert!(heard.recv_timeout(NOTHING).is_err());
}

#[test]
fn stopping_and_session_closed_interrupt_active_press_and_allow_reentry() {
    let source = Arc::new(WaylandHotkeySource::unwatched());
    source.register(ctrl_space("talk")).unwrap();

    let weak: Weak<WaylandHotkeySource> = Arc::downgrade(&source);
    let (tx, rx) = channel();
    source
        .listen(Box::new(move |notice| {
            if let Some(source) = weak.upgrade() {
                source.stop_listening().unwrap();
            }
            let _ = tx.send(notice);
        }))
        .unwrap();
    source.handle_activated("talk", 10);
    assert_eq!(
        state_of(&rx.recv_timeout(ARRIVES).unwrap()),
        Some(("talk".to_owned(), ShortcutState::Pressed))
    );
    assert_eq!(
        state_of(&rx.recv_timeout(ARRIVES).unwrap()),
        Some(("talk".to_owned(), ShortcutState::Interrupted))
    );
    assert!(!source.is_listening());

    let (again, again_listener) = channel_listener();
    let mut again_listener = Some(again_listener);
    let (seen, listener_tx) = (Arc::new(Mutex::new(Vec::new())), channel::<bool>());
    let seen_cb = Arc::clone(&seen);
    let weak: Weak<WaylandHotkeySource> = Arc::downgrade(&source);
    source
        .listen(Box::new(move |notice| {
            seen_cb.lock().unwrap().push(notice.clone());
            if let HotkeyNotice::WatchingStopped = notice
                && let Some(source) = weak.upgrade()
                && let Some(next) = again_listener.take()
            {
                let _ = listener_tx.0.send(source.listen(next).is_ok());
            }
        }))
        .unwrap();
    source.handle_activated("talk", 50);
    source.handle_session_closed();

    assert!(listener_tx.1.recv_timeout(ARRIVES).unwrap());
    assert!(source.is_listening());
    let recorded: Vec<_> = seen.lock().unwrap().iter().map(state_of).collect();
    assert_eq!(
        recorded,
        [
            Some(("talk".to_owned(), ShortcutState::Pressed)),
            Some(("talk".to_owned(), ShortcutState::Interrupted)),
            None,
        ]
    );

    source.handle_activated("talk", 60);
    assert_eq!(
        state_of(&again.recv_timeout(ARRIVES).unwrap().0),
        Some(("talk".to_owned(), ShortcutState::Pressed))
    );
    source.stop_listening().unwrap();
}

#[cfg(not(target_os = "linux"))]
#[test]
fn constructing_live_wayland_source_outside_linux_returns_unsupported() {
    let err = WaylandHotkeySource::new()
        .err()
        .expect("live Wayland source must fail on non-Linux hosts");
    assert_eq!(err.kind, ErrorKind::Unsupported);
}
