//! Lifecycle, delivery thread and interruption checks for `X11HotkeySource`. Uses `unwatched()`
//! so these run deterministically on every OS without requiring an X server.

mod support;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Barrier, Mutex, Weak};
use std::thread::{self, ThreadId};
use std::time::Duration;

use dictation_api::{HotkeySource, ShortcutListener};
use dictation_types::{
    HotkeyBinding, HotkeyNotice, HotkeyTriggerMode, KeyCode, ModifierKey, ShortcutState,
};
use platform_linux::X11HotkeySource;
use platform_linux::x11::keys::kc;
use platform_linux::x11::{InputEvent, InputKind};
use support::*;

const ARRIVES: Duration = Duration::from_secs(5);
const NOTHING: Duration = Duration::from_millis(100);

fn right_alt_down() -> InputEvent {
    InputEvent::new(
        InputKind::KeyDown {
            keycode: kc::RIGHT_ALT,
            repeat: false,
        },
        10,
    )
}

fn right_alt_up() -> InputEvent {
    InputEvent::new(
        InputKind::KeyUp {
            keycode: kc::RIGHT_ALT,
        },
        20,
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

fn talk_source() -> X11HotkeySource {
    let source = X11HotkeySource::unwatched();
    source
        .register(lone("talk", ModifierKey::RightAlt))
        .unwrap();
    source
}

#[test]
fn bindings_are_kept_listed_and_removed() {
    let source = X11HotkeySource::unwatched();
    source
        .register(lone("talk", ModifierKey::RightAlt))
        .unwrap();
    source
        .register(lone_toggle("caps", ModifierKey::CapsLock))
        .unwrap();
    assert_eq!(
        source
            .register(lone("bad-caps", ModifierKey::CapsLock))
            .unwrap_err()
            .kind,
        dictation_types::ErrorKind::Validation
    );
    assert_eq!(
        source
            .register(lone("bad-fn", ModifierKey::Fn))
            .unwrap_err()
            .kind,
        dictation_types::ErrorKind::Validation
    );
    assert_eq!(source.list_bindings().unwrap().len(), 2);
    assert!(source.unregister(&id("talk")).unwrap());
    assert!(!source.unregister(&id("talk")).unwrap());
    source.clear().unwrap();
    assert!(source.list_bindings().unwrap().is_empty());
}

#[test]
fn listener_hears_presses_in_order_on_a_dedicated_delivery_thread() {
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
    thread::sleep(NOTHING);
    assert_eq!(seen.lock().unwrap().len(), 2);
}

#[test]
fn slow_listener_does_not_block_input_handling() {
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
fn listener_can_register_escape_and_stop_listening_reentrantly() {
    let source = Arc::new(talk_source());
    let weak: Weak<X11HotkeySource> = Arc::downgrade(&source);
    let (sender, heard) = channel();
    source
        .listen(Box::new(move |notice| {
            if let Some(source) = weak.upgrade() {
                source
                    .register(HotkeyBinding::combination(
                        id("cancel-dictation"),
                        vec![],
                        KeyCode::Escape,
                        HotkeyTriggerMode::ToggleOnPress,
                    ))
                    .unwrap();
                source.stop_listening().unwrap();
            }
            let _ = sender.send(notice);
        }))
        .unwrap();

    source.handle_input(right_alt_down());
    let first = heard.recv_timeout(ARRIVES).unwrap();
    assert_eq!(state_of(&first), Some(ShortcutState::Pressed));
    let second = heard.recv_timeout(ARRIVES).unwrap();
    assert_eq!(state_of(&second), Some(ShortcutState::Interrupted));
    assert!(heard.recv_timeout(NOTHING).is_err());
    assert_eq!(source.list_bindings().unwrap().len(), 2);
    assert!(!source.is_listening());
}

#[test]
fn listening_again_replaces_the_listener() {
    let source = talk_source();
    let (first, listener) = channel_listener();
    source.listen(listener).unwrap();
    source.handle_input(right_alt_down());

    let (second, listener) = channel_listener();
    source.listen(listener).unwrap();
    source.handle_input(right_alt_up());

    assert_eq!(
        state_of(&first.recv_timeout(ARRIVES).unwrap().0),
        Some(ShortcutState::Pressed)
    );
    assert_eq!(
        state_of(&second.recv_timeout(ARRIVES).unwrap().0),
        Some(ShortcutState::Released)
    );
    assert!(first.recv_timeout(NOTHING).is_err());
}

#[test]
fn watching_stopped_interrupts_active_press_emits_notice_and_allows_relistening() {
    let source = Arc::new(talk_source());
    let weak: Weak<X11HotkeySource> = Arc::downgrade(&source);
    let (again, again_listener) = channel_listener();
    let mut again_listener = Some(again_listener);
    let (tx, rx) = channel();
    let (notice_tx, notice_rx) = channel();

    source
        .listen(Box::new(move |notice| {
            let _ = notice_tx.send(notice.clone());
            if let HotkeyNotice::WatchingStopped = notice
                && let Some(source) = weak.upgrade()
            {
                let before = source.is_listening();
                let relistened = again_listener.take().map(|l| source.listen(l).is_ok());
                let after = source.is_listening();
                let _ = tx.send((before, relistened, after));
            }
        }))
        .unwrap();

    source.handle_input(right_alt_down());
    source.watching_stopped();

    let notices: Vec<_> = (0..3)
        .map(|_| notice_rx.recv_timeout(ARRIVES).unwrap())
        .collect();
    assert_eq!(state_of(&notices[0]), Some(ShortcutState::Pressed));
    assert_eq!(state_of(&notices[1]), Some(ShortcutState::Interrupted));
    assert_eq!(notices[2], HotkeyNotice::WatchingStopped);

    let (before, relistened, after) = rx.recv_timeout(ARRIVES).unwrap();
    assert!(!before);
    assert_eq!(relistened, Some(true));
    assert!(after);

    source.handle_input(right_alt_down());
    assert_eq!(
        state_of(&again.recv_timeout(ARRIVES).unwrap().0),
        Some(ShortcutState::Pressed)
    );
}

#[test]
fn concurrent_listen_and_stop_converge_consistently() {
    for _ in 0..20 {
        let source = Arc::new(talk_source());
        let (seen, listener) = recording();
        let barrier = Arc::new(Barrier::new(2));
        let t_listen = {
            let (source, barrier) = (Arc::clone(&source), Arc::clone(&barrier));
            thread::spawn(move || {
                barrier.wait();
                source.listen(listener).unwrap();
            })
        };
        let t_stop = {
            let (source, barrier) = (Arc::clone(&source), Arc::clone(&barrier));
            thread::spawn(move || {
                barrier.wait();
                source.stop_listening().unwrap();
            })
        };
        t_listen.join().unwrap();
        t_stop.join().unwrap();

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
fn stopping_when_not_listening_is_ok() {
    let source = X11HotkeySource::unwatched();
    source.stop_listening().unwrap();
    source.stop_listening().unwrap();
}

#[cfg(not(target_os = "linux"))]
#[test]
fn constructing_live_x11_source_outside_linux_returns_unsupported() {
    let err = X11HotkeySource::new()
        .err()
        .expect("live X11 source must fail on non-Linux hosts");
    assert_eq!(err.kind, dictation_types::ErrorKind::Unsupported);
}
