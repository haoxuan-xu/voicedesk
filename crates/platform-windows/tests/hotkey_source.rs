mod support;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Barrier, Mutex, Weak};
use std::thread::{self, ThreadId};
use std::time::Duration;

use dictation_api::{HotkeySource, ShortcutListener};
use dictation_types::{ErrorKind, HotkeyNotice, ModifierKey, ShortcutState};
use platform_windows::keys::vk;
use platform_windows::{HotkeyTuning, InputEvent, InputKind, WindowsHotkeySource};
use support::*;

const ARRIVES: Duration = Duration::from_secs(5);
const NOTHING: Duration = Duration::from_millis(100);

fn right_alt_down() -> InputEvent {
    InputEvent::new(InputKind::KeyDown { key: vk::RIGHT_ALT }, 10)
}

fn right_alt_up() -> InputEvent {
    InputEvent::new(InputKind::KeyUp { key: vk::RIGHT_ALT }, 20)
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

fn recording() -> (Arc<Mutex<Vec<HotkeyNotice>>>, ShortcutListener) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&seen);
    (
        seen,
        Box::new(move |notice| sink.lock().unwrap().push(notice)),
    )
}

fn state_of(notice: &HotkeyNotice) -> Option<ShortcutState> {
    match notice {
        HotkeyNotice::Shortcut(event) => Some(event.state),
        HotkeyNotice::WatchingStopped => None,
    }
}

fn talk_source() -> WindowsHotkeySource {
    let source = WindowsHotkeySource::unwatched();
    source
        .register(lone("talk", ModifierKey::RightAlt))
        .unwrap();
    source
}

#[test]
fn bindings_are_kept_listed_validated_and_removed() {
    let source = WindowsHotkeySource::new();
    source
        .register(lone("talk", ModifierKey::RightAlt))
        .unwrap();
    source
        .register(lone_toggle("caps", ModifierKey::CapsLock))
        .unwrap();
    assert_eq!(
        source
            .register(lone("fn", ModifierKey::Fn))
            .unwrap_err()
            .kind,
        ErrorKind::Validation
    );
    assert_eq!(source.list_bindings().unwrap().len(), 2);
    assert!(source.unregister(&id("talk")).unwrap());
    assert!(!source.unregister(&id("talk")).unwrap());
    source.clear().unwrap();
    assert!(source.list_bindings().unwrap().is_empty());
}

#[test]
fn with_tuning_rejects_zero_values() {
    let err = WindowsHotkeySource::with_tuning(HotkeyTuning {
        hook_health_check_interval_ms: 0,
        hook_silent_before_probe_ms: 5000,
        hook_probe_timeout_ms: 1000,
        hook_missed_probes_before_stopped: 2,
    })
    .err()
    .expect("zero interval must fail");
    assert_eq!(err.kind, ErrorKind::Validation);
}

#[test]
fn listener_hears_presses_in_order_on_dedicated_delivery_thread() {
    let source = talk_source();
    let (heard, listener) = channel_listener();
    source.listen(listener).unwrap();
    assert!(source.is_listening());
    source.handle_input(right_alt_down());
    source.handle_input(right_alt_up());
    let (first, first_thread) = heard.recv_timeout(ARRIVES).unwrap();
    let (second, second_thread) = heard.recv_timeout(ARRIVES).unwrap();
    assert_eq!(state_of(&first), Some(ShortcutState::Pressed));
    assert_eq!(state_of(&second), Some(ShortcutState::Released));
    assert_ne!(first_thread, thread::current().id());
    assert_eq!(first_thread, second_thread);
}

#[test]
fn binding_change_reaches_listener_on_delivery_thread() {
    let source = talk_source();
    let (heard, listener) = channel_listener();
    source.listen(listener).unwrap();
    source.handle_input(right_alt_down());
    source.unregister(&id("talk")).unwrap();
    let (pressed, delivery) = heard.recv_timeout(ARRIVES).unwrap();
    let (interrupted, thread) = heard.recv_timeout(ARRIVES).unwrap();
    assert_eq!(state_of(&pressed), Some(ShortcutState::Pressed));
    assert_eq!(state_of(&interrupted), Some(ShortcutState::Interrupted));
    assert_eq!(thread, delivery);
    assert_ne!(thread, thread::current().id());
}

#[test]
fn stopping_delivers_interruption_before_returning_and_nothing_after() {
    let source = talk_source();
    let (seen, listener) = recording();
    source.listen(listener).unwrap();
    source.handle_input(right_alt_down());
    source.stop_listening().unwrap();
    let states: Vec<_> = seen.lock().unwrap().iter().map(state_of).collect();
    assert_eq!(
        states,
        [
            Some(ShortcutState::Pressed),
            Some(ShortcutState::Interrupted),
        ]
    );
    assert!(!source.is_listening());
    source.handle_input(right_alt_up());
    source.handle_input(right_alt_down());
    source.unregister(&id("talk")).unwrap();
    thread::sleep(NOTHING);
    assert_eq!(seen.lock().unwrap().len(), 2);
}

#[test]
fn slow_listener_does_not_block_hook_input() {
    let source = talk_source();
    let (entered_tx, entered_rx) = channel();
    let (release_tx, release_rx) = channel();
    let (sender, heard) = channel();
    let first_call = AtomicBool::new(true);
    source
        .listen(Box::new(move |notice| {
            if first_call.swap(false, Ordering::SeqCst) {
                let _ = entered_tx.send(());
                let _ = release_rx.recv_timeout(ARRIVES);
            }
            let _ = sender.send(notice);
        }))
        .unwrap();
    source.handle_input(right_alt_down());
    entered_rx
        .recv_timeout(ARRIVES)
        .expect("listener started handling the first notice");
    source.handle_input(right_alt_up());
    assert!(
        heard.try_recv().is_err(),
        "second handle_input must return before the blocked listener finishes"
    );
    release_tx.send(()).unwrap();
    assert_eq!(
        state_of(&heard.recv_timeout(ARRIVES).unwrap()),
        Some(ShortcutState::Pressed)
    );
    assert_eq!(
        state_of(&heard.recv_timeout(ARRIVES).unwrap()),
        Some(ShortcutState::Released)
    );
}

#[test]
fn listener_can_reenter_source_and_stop_listening_without_deadlock() {
    let source = Arc::new(talk_source());
    let weak: Weak<WindowsHotkeySource> = Arc::downgrade(&source);
    let (sender, heard) = channel();
    source
        .listen(Box::new(move |notice| {
            if let Some(source) = weak.upgrade() {
                source
                    .register(lone_toggle("other", ModifierKey::CapsLock))
                    .unwrap();
                source.stop_listening().unwrap();
            }
            let _ = sender.send(notice);
        }))
        .unwrap();
    source.handle_input(right_alt_down());
    let notice = heard.recv_timeout(ARRIVES).unwrap();
    assert_eq!(state_of(&notice), Some(ShortcutState::Pressed));
    let notice = heard.recv_timeout(ARRIVES).unwrap();
    assert_eq!(state_of(&notice), Some(ShortcutState::Interrupted));
    assert!(heard.recv_timeout(NOTHING).is_err());
    assert_eq!(source.list_bindings().unwrap().len(), 2);
    assert!(!source.is_listening());
}

#[test]
fn listening_again_replaces_listener_for_later_notices() {
    let source = talk_source();
    let (first, listener) = channel_listener();
    source.listen(listener).unwrap();
    source.handle_input(right_alt_down());
    let (second, listener) = channel_listener();
    source.listen(listener).unwrap();
    source.handle_input(right_alt_up());
    let (pressed, _) = first.recv_timeout(ARRIVES).unwrap();
    assert_eq!(state_of(&pressed), Some(ShortcutState::Pressed));
    let (released, _) = second.recv_timeout(ARRIVES).unwrap();
    assert_eq!(state_of(&released), Some(ShortcutState::Released));
    assert!(first.recv_timeout(NOTHING).is_err());
}

#[test]
fn watching_stopped_interrupts_active_press_and_notifies_listener() {
    let source = talk_source();
    let (heard, listener) = channel_listener();
    source.listen(listener).unwrap();
    source.handle_input(right_alt_down());
    source.watching_stopped();
    let notices: Vec<_> = (0..3)
        .map(|_| heard.recv_timeout(ARRIVES).unwrap().0)
        .collect();
    assert_eq!(state_of(&notices[0]), Some(ShortcutState::Pressed));
    assert_eq!(state_of(&notices[1]), Some(ShortcutState::Interrupted));
    assert_eq!(notices[2], HotkeyNotice::WatchingStopped);
    source.handle_input(right_alt_up());
    assert!(heard.recv_timeout(NOTHING).is_err());
}

#[test]
fn listener_told_watching_stopped_sees_not_listening_and_can_restart() {
    let source = Arc::new(talk_source());
    let weak: Weak<WindowsHotkeySource> = Arc::downgrade(&source);
    let (again, again_listener) = channel_listener();
    let mut again_listener = Some(again_listener);
    let (sender, checks) = channel();
    source
        .listen(Box::new(move |notice| {
            let HotkeyNotice::WatchingStopped = notice else {
                return;
            };
            let Some(source) = weak.upgrade() else {
                return;
            };
            let before = source.is_listening();
            let listened = again_listener
                .take()
                .map(|listener| source.listen(listener).is_ok());
            let after = source.is_listening();
            let _ = sender.send((before, listened, after));
        }))
        .unwrap();
    assert!(source.is_listening());
    source.watching_stopped();
    let (before, listened, after) = checks.recv_timeout(ARRIVES).unwrap();
    assert!(!before);
    assert_eq!(listened, Some(true));
    assert!(after);
    source.handle_input(right_alt_down());
    let (pressed, _) = again.recv_timeout(ARRIVES).unwrap();
    assert_eq!(state_of(&pressed), Some(ShortcutState::Pressed));
}

#[test]
fn concurrent_listen_and_stop_leave_consistent_state() {
    for _ in 0..20 {
        let source = Arc::new(talk_source());
        let (seen, listener) = recording();
        let start = Arc::new(Barrier::new(2));
        let listening = {
            let (source, start) = (Arc::clone(&source), Arc::clone(&start));
            thread::spawn(move || {
                start.wait();
                source.listen(listener).unwrap();
            })
        };
        let stopping = {
            let (source, start) = (Arc::clone(&source), Arc::clone(&start));
            thread::spawn(move || {
                start.wait();
                source.stop_listening().unwrap();
            })
        };
        listening.join().unwrap();
        stopping.join().unwrap();
        let listening = source.is_listening();
        source.handle_input(right_alt_down());
        source.stop_listening().unwrap();
        let heard_press = seen
            .lock()
            .unwrap()
            .iter()
            .any(|notice| state_of(notice) == Some(ShortcutState::Pressed));
        assert_eq!(heard_press, listening);
    }
}

#[test]
fn stopping_when_not_listening_is_not_an_error() {
    let source = WindowsHotkeySource::new();
    source.stop_listening().unwrap();
    source.stop_listening().unwrap();
}

#[cfg(not(target_os = "windows"))]
#[test]
fn real_system_listen_fails_without_keeping_listener_off_windows() {
    let source = WindowsHotkeySource::new();
    source
        .register(lone("talk", ModifierKey::RightAlt))
        .unwrap();
    let (heard, listener) = channel_listener();
    let err = source.listen(listener).expect_err("must fail off Windows");
    assert_eq!(err.kind, ErrorKind::Unsupported);
    assert!(!source.is_listening());
    source.handle_input(right_alt_down());
    assert!(heard.recv_timeout(NOTHING).is_err());
}
