//! Watches keyboard and mouse through an event tap on its own thread. The callback only runs
//! the matcher and queues notices, so the system does not turn the tap off for being slow.

use std::ffi::c_void;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::{NonNull, null_mut};
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};

use dictation_types::{AppError, AppResult, PermissionKind};
use objc2_core_foundation::{CFMachPort, CFRetained, CFRunLoop, kCFRunLoopCommonModes};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement,
    CGEventTapProxy, CGEventType,
};

use crate::clock::now_ms;
use crate::hotkeys::Shared;
use crate::input::{Disposition, InputEvent, InputKind};
use crate::keyboard::OWN_EVENT_MARK;
use crate::permissions::accessibility_granted;

/// The events the tap asks for: keys, modifier changes, the extra mouse buttons, and the main
/// buttons and scrolling. The main buttons and scrolling always go through: a click, a drag or
/// a scroll interrupts a modifier down on its own, and one cannot go down while a main button
/// is held.
const EVENTS: u64 = (1 << CGEventType::KeyDown.0)
    | (1 << CGEventType::KeyUp.0)
    | (1 << CGEventType::FlagsChanged.0)
    | (1 << CGEventType::OtherMouseDown.0)
    | (1 << CGEventType::OtherMouseUp.0)
    | (1 << CGEventType::OtherMouseDragged.0)
    | (1 << CGEventType::LeftMouseDown.0)
    | (1 << CGEventType::LeftMouseUp.0)
    | (1 << CGEventType::LeftMouseDragged.0)
    | (1 << CGEventType::RightMouseDown.0)
    | (1 << CGEventType::RightMouseUp.0)
    | (1 << CGEventType::RightMouseDragged.0)
    | (1 << CGEventType::ScrollWheel.0);

struct Context {
    shared: Arc<Shared>,
    /// The tap, so the callback can turn it back on after the system turns it off.
    port: AtomicPtr<CFMachPort>,
    /// Set when the system turned the tap off because the permission was taken away.
    revoked: AtomicBool,
}

/// The watcher thread's run loop, for stopping it from another thread.
struct RunLoopHandle(CFRetained<CFRunLoop>);

// SAFETY: run loop objects are thread-safe, and the handle is used only to stop the loop.
unsafe impl Send for RunLoopHandle {}

/// A running event tap. Dropping it stops the tap and waits for its thread to end. When the
/// system tears the tap down, the thread tells the listener and ends on its own.
pub(crate) struct EventTap {
    stop: Arc<AtomicBool>,
    run_loop: RunLoopHandle,
    thread: Option<JoinHandle<()>>,
}

impl EventTap {
    /// Fails when the system refuses it, which it does without the
    /// Accessibility permission.
    pub(crate) fn start(shared: Arc<Shared>) -> AppResult<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let (started_tx, started_rx) = mpsc::channel();
        let thread_stop = Arc::clone(&stop);
        let thread = thread::Builder::new()
            .name("shortcut-watcher".to_owned())
            .spawn(move || run(shared, thread_stop, started_tx))
            .map_err(|err| {
                AppError::hotkey(format!("could not start watching the keyboard: {err}"))
            })?;
        match started_rx.recv() {
            Ok(Ok(run_loop)) => Ok(Self {
                stop,
                run_loop,
                thread: Some(thread),
            }),
            Ok(Err(err)) => {
                let _ = thread.join();
                Err(err)
            }
            Err(_) => {
                let _ = thread.join();
                Err(AppError::hotkey(
                    "the keyboard watcher stopped before it started",
                ))
            }
        }
    }
}

impl Drop for EventTap {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let Some(thread) = self.thread.take() else {
            return;
        };
        while !thread.is_finished() {
            self.run_loop.0.stop();
            thread::yield_now();
        }
        let _ = thread.join();
    }
}

fn run(
    shared: Arc<Shared>,
    stop: Arc<AtomicBool>,
    started: mpsc::Sender<AppResult<RunLoopHandle>>,
) {
    let watcher = Arc::clone(&shared);
    let context = Box::into_raw(Box::new(Context {
        shared,
        port: AtomicPtr::new(null_mut()),
        revoked: AtomicBool::new(false),
    }));
    // SAFETY: the callback matches the tap's signature; `context` outlives the tap.
    let port = unsafe {
        CGEvent::tap_create(
            CGEventTapLocation::HIDEventTap,
            CGEventTapPlacement::HeadInsertEventTap,
            CGEventTapOptions::Default,
            EVENTS,
            Some(on_event),
            context.cast(),
        )
    };
    let Some(port) = port else {
        // SAFETY: made above and never handed to a tap.
        drop(unsafe { Box::from_raw(context) });
        let _ = started.send(Err(AppError::permission_denied(
            Some(PermissionKind::Accessibility),
            "macOS did not let this application watch the keyboard; it needs the Accessibility permission",
        )));
        return;
    };
    // SAFETY: `context` is valid; the port it points to lives until the end of this function.
    unsafe { &*context }.port.store(
        std::ptr::from_ref::<CFMachPort>(&port).cast_mut(),
        Ordering::Release,
    );
    let attached = CFMachPort::new_run_loop_source(None, Some(&port), 0).zip(CFRunLoop::current());
    let Some((source, run_loop)) = attached else {
        port.invalidate();
        // SAFETY: the tap is invalidated, so the callback no longer runs.
        drop(unsafe { Box::from_raw(context) });
        let _ = started.send(Err(AppError::hotkey(
            "could not attach the keyboard watcher",
        )));
        return;
    };
    // SAFETY: a constant string the system defines.
    run_loop.add_source(Some(&source), unsafe { kCFRunLoopCommonModes });
    let _ = started.send(Ok(RunLoopHandle(run_loop.clone())));
    // SAFETY: `context` is valid until it is dropped below.
    let revoked = || unsafe { &*context }.revoked.load(Ordering::Acquire);
    while !stop.load(Ordering::Acquire) && port.is_valid() && !revoked() {
        CFRunLoop::run();
    }
    source.invalidate();
    port.invalidate();
    // SAFETY: the tap is invalidated and its source removed, so the callback no longer runs.
    drop(unsafe { Box::from_raw(context) });
    if !stop.load(Ordering::Acquire) {
        watcher.watching_stopped(now_ms());
    }
}

fn read(event_type: CGEventType, event: &CGEvent) -> Option<InputEvent> {
    let field = |field| CGEvent::integer_value_field(Some(event), field);
    let key = || field(CGEventField::KeyboardEventKeycode) as u16;
    let kind = match event_type {
        CGEventType::KeyDown => InputKind::KeyDown {
            key: key(),
            repeat: field(CGEventField::KeyboardEventAutorepeat) != 0,
        },
        CGEventType::KeyUp => InputKind::KeyUp { key: key() },
        CGEventType::FlagsChanged => InputKind::FlagsChanged { key: key() },
        CGEventType::OtherMouseDown | CGEventType::LeftMouseDown | CGEventType::RightMouseDown => {
            InputKind::MouseDown {
                button: field(CGEventField::MouseEventButtonNumber),
            }
        }
        CGEventType::OtherMouseUp | CGEventType::LeftMouseUp | CGEventType::RightMouseUp => {
            InputKind::MouseUp {
                button: field(CGEventField::MouseEventButtonNumber),
            }
        }
        CGEventType::OtherMouseDragged
        | CGEventType::LeftMouseDragged
        | CGEventType::RightMouseDragged => InputKind::MouseDragged {
            button: field(CGEventField::MouseEventButtonNumber),
        },
        CGEventType::ScrollWheel => InputKind::Scroll,
        _ => return None,
    };
    Some(InputEvent::new(
        kind,
        CGEvent::flags(Some(event)).0,
        now_ms(),
    ))
}

/// Whether the system lets this application make the shortcuts' tap now. A grant kept for an
/// earlier build of the application still reads as granted, yet no tap can be made with it.
pub(crate) fn can_tap() -> bool {
    // SAFETY: the callback matches the tap's signature and is never run: the tap joins no loop.
    let port = unsafe {
        CGEvent::tap_create(
            CGEventTapLocation::HIDEventTap,
            CGEventTapPlacement::HeadInsertEventTap,
            CGEventTapOptions::Default,
            1 << CGEventType::FlagsChanged.0,
            Some(pass_through),
            null_mut(),
        )
    };
    port.inspect(|port| port.invalidate()).is_some()
}

unsafe extern "C-unwind" fn pass_through(
    _proxy: CGEventTapProxy,
    _event_type: CGEventType,
    event: NonNull<CGEvent>,
    _user_info: *mut c_void,
) -> *mut CGEvent {
    event.as_ptr()
}

fn handle_tap_disabled(shared: &Shared, timestamp_ms: u64) {
    shared.tap_disabled(timestamp_ms);
}

unsafe extern "C-unwind" fn on_event(
    _proxy: CGEventTapProxy,
    event_type: CGEventType,
    event: NonNull<CGEvent>,
    user_info: *mut c_void,
) -> *mut CGEvent {
    let pass = event.as_ptr();
    // SAFETY: `user_info` is the context `run` made, alive while the tap is.
    let context = unsafe { &*user_info.cast::<Context>() };
    // SAFETY: the system hands a valid event for the duration of the call.
    let event = unsafe { event.as_ref() };
    let disposition = catch_unwind(AssertUnwindSafe(|| {
        if event_type == CGEventType::TapDisabledByTimeout
            || event_type == CGEventType::TapDisabledByUserInput
        {
            handle_tap_disabled(&context.shared, now_ms());
            if !accessibility_granted() {
                context.revoked.store(true, Ordering::Release);
                if let Some(run_loop) = CFRunLoop::current() {
                    run_loop.stop();
                }
                return Disposition::PassThrough;
            }
            let port = context.port.load(Ordering::Acquire);
            if !port.is_null() {
                // SAFETY: the port lives as long as the context.
                CGEvent::tap_enable(unsafe { &*port }, true);
            }
            return Disposition::PassThrough;
        }
        if CGEvent::integer_value_field(Some(event), CGEventField::EventSourceUserData)
            == OWN_EVENT_MARK
        {
            return Disposition::PassThrough;
        }
        match read(event_type, event) {
            Some(input) => context.shared.handle(input),
            None => Disposition::PassThrough,
        }
    }));
    match disposition {
        Ok(Disposition::Swallow) => null_mut(),
        _ => pass,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::channel;
    use std::time::Duration;

    use dictation_api::HotkeySource;
    use dictation_types::{
        HotkeyBinding, HotkeyNotice, HotkeyTriggerMode, ModifierKey, ShortcutId, ShortcutState,
    };

    use super::handle_tap_disabled;
    use crate::MacosHotkeySource;
    use crate::input::{InputEvent, InputKind};
    use crate::keys::{flags, vk};

    #[test]
    fn tap_disabled_releases_held_shortcut_instead_of_interrupting() {
        let source = MacosHotkeySource::unwatched();
        source
            .register(HotkeyBinding::standalone_modifier(
                ShortcutId::new("talk"),
                ModifierKey::RightAlt,
                HotkeyTriggerMode::HoldToTalk,
            ))
            .unwrap();
        let (tx, rx) = channel();
        source
            .listen(Box::new(move |notice| {
                let _ = tx.send(notice);
            }))
            .unwrap();

        let right_option_flags = flags::OPTION | flags::RIGHT_OPTION;
        source.handle_input(InputEvent::new(
            InputKind::FlagsChanged {
                key: vk::RIGHT_OPTION,
            },
            right_option_flags,
            1,
        ));
        handle_tap_disabled(source.shared(), 2);

        let wait = Duration::from_secs(2);
        let first = rx.recv_timeout(wait).unwrap();
        let second = rx.recv_timeout(wait).unwrap();
        assert!(matches!(
            first,
            HotkeyNotice::Shortcut(ev) if ev.state == ShortcutState::Pressed
        ));
        assert!(
            matches!(
                second,
                HotkeyNotice::Shortcut(ref ev) if ev.state == ShortcutState::Released
            ),
            "system tap disable must release a held shortcut instead of interrupting it: {second:?}"
        );
    }
}
