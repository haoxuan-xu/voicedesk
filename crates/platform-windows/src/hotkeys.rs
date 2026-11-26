use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use dictation_api::{HotkeySource, KeyCaptureListener, ShortcutListener};
use dictation_types::{
    AppResult, HotkeyBinding, HotkeyNotice, KeyCaptureNotice, ShortcutEvent, ShortcutId,
};

use crate::clock::now_ms;
use crate::config::{HotkeyTuning, PlatformConfig};
use crate::delivery::{Delivery, Message};
use crate::input::{HookAction, InputEvent};
use crate::key_capture::KeyCaptureState;
use crate::shortcut_matcher::ShortcutMatcher;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Shared state between the hook thread, delivery thread, and `HotkeySource` callers. Notices are
/// queued while the matcher lock is held so delivery order strictly matches event order.
pub(crate) struct Shared {
    matcher: Mutex<ShortcutMatcher>,
    capture: Mutex<Option<KeyCaptureState>>,
    sender: Mutex<Option<Sender<Message<HotkeyNotice>>>>,
    capture_sender: Mutex<Option<Sender<Message<KeyCaptureNotice>>>>,
    /// Cleared before queuing `WatchingStopped` so a listener that calls `listen` immediately
    /// installs fresh hooks.
    watching: AtomicBool,
}

impl Shared {
    fn new(matcher: ShortcutMatcher) -> Self {
        Self {
            matcher: Mutex::new(matcher),
            capture: Mutex::new(None),
            sender: Mutex::new(None),
            capture_sender: Mutex::new(None),
            watching: AtomicBool::new(false),
        }
    }

    fn set_watching(&self, watching: bool) {
        self.watching.store(watching, Ordering::Release);
    }

    fn is_watching(&self) -> bool {
        self.watching.load(Ordering::Acquire)
    }

    fn change<T>(&self, change: impl FnOnce(&mut ShortcutMatcher) -> T) -> T {
        let mut matcher = lock(&self.matcher);
        let result = change(&mut matcher);
        self.queue(
            matcher
                .take_pending()
                .into_iter()
                .map(HotkeyNotice::Shortcut),
        );
        result
    }

    pub(crate) fn handle(&self, input: InputEvent) -> HookAction {
        {
            let mut capture = lock(&self.capture);
            if let Some(state) = capture.as_mut() {
                let (events, action) = state.handle(input);
                self.queue_capture(events.into_iter().map(KeyCaptureNotice::Key));
                return action;
            }
        }
        let mut matcher = lock(&self.matcher);
        let (events, action) = matcher.handle(input);
        self.queue(events.into_iter().map(HotkeyNotice::Shortcut));
        action
    }

    pub(crate) fn interrupt(&self, timestamp_ms: u64) {
        let mut matcher = lock(&self.matcher);
        let event: Option<ShortcutEvent> = matcher.interrupt(timestamp_ms);
        self.queue(event.map(HotkeyNotice::Shortcut));
    }

    /// Marks watching as stopped before queueing the interruption and `WatchingStopped`.
    pub(crate) fn watching_stopped(&self, timestamp_ms: u64) {
        {
            let mut capture = lock(&self.capture);
            if capture.take().is_some() {
                self.set_watching(false);
                self.queue_capture([KeyCaptureNotice::CaptureStopped]);
                return;
            }
        }
        let mut matcher = lock(&self.matcher);
        self.set_watching(false);
        let event = matcher.interrupt(timestamp_ms);
        self.queue(
            event
                .map(HotkeyNotice::Shortcut)
                .into_iter()
                .chain([HotkeyNotice::WatchingStopped]),
        );
    }

    fn queue(&self, notices: impl IntoIterator<Item = HotkeyNotice>) {
        if let Some(sender) = lock(&self.sender).as_ref() {
            for notice in notices {
                let _ = sender.send(Message::Notice(notice));
            }
        }
    }

    fn queue_capture(&self, notices: impl IntoIterator<Item = KeyCaptureNotice>) {
        if let Some(sender) = lock(&self.capture_sender).as_ref() {
            for notice in notices {
                let _ = sender.send(Message::Notice(notice));
            }
        }
    }
}

#[derive(Default)]
struct Control {
    #[cfg(target_os = "windows")]
    hooks: Option<crate::hook::HookLoop>,
    delivery: Option<Delivery>,
    capture_delivery: Option<Delivery>,
}

/// Global shortcuts watched via Windows low-level keyboard and mouse hooks (`WH_KEYBOARD_LL` and
/// `WH_MOUSE_LL`) on a dedicated message-loop thread. Combinations with a main key and bound mouse
/// side buttons are swallowed; modifier-only shortcuts (single or multi-modifier) pass through,
/// with an unassigned key mask injected before Win or Alt releases that would otherwise open the
/// Start menu or focus a window menu bar.
pub struct WindowsHotkeySource {
    shared: Arc<Shared>,
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    tuning: HotkeyTuning,
    watch_system: bool,
    control: Mutex<Control>,
}

impl Default for WindowsHotkeySource {
    fn default() -> Self {
        Self::new()
    }
}

impl WindowsHotkeySource {
    pub fn new() -> Self {
        let config = PlatformConfig::bundled().expect("bundled Windows configuration is valid");
        Self::build(config.hotkeys, true)
    }

    pub fn with_tuning(tuning: HotkeyTuning) -> AppResult<Self> {
        tuning.validate()?;
        Ok(Self::build(tuning, true))
    }

    /// A source that never installs OS hooks: events arrive only through [`Self::handle_input`].
    /// Intended for tests.
    pub fn unwatched() -> Self {
        let config = PlatformConfig::bundled().expect("bundled Windows configuration is valid");
        Self::build(config.hotkeys, false)
    }

    fn build(tuning: HotkeyTuning, watch_system: bool) -> Self {
        #[cfg(target_os = "windows")]
        let matcher = if watch_system {
            ShortcutMatcher::with_key_state(Box::new(crate::key_state::SystemKeyState))
        } else {
            ShortcutMatcher::new()
        };
        #[cfg(not(target_os = "windows"))]
        let matcher = ShortcutMatcher::new();
        Self {
            shared: Arc::new(Shared::new(matcher)),
            tuning,
            watch_system,
            control: Mutex::new(Control::default()),
        }
    }

    /// Feeds an input event directly into the matcher without OS hooks.
    pub fn handle_input(&self, input: InputEvent) -> HookAction {
        self.shared.handle(input)
    }

    /// Simulates the system silently removing a low-level hook: interrupts any active press and
    /// notifies the listener with `WatchingStopped`.
    pub fn watching_stopped(&self) {
        self.shared.watching_stopped(now_ms());
    }

    /// Returns false once watching stops (including before the listener hears `WatchingStopped`).
    pub fn is_listening(&self) -> bool {
        let control = lock(&self.control);
        control.delivery.is_some() && self.shared.is_watching()
    }

    fn start_watching(&self, control: &mut Control) -> AppResult<()> {
        self.shared.set_watching(true);
        let started = if self.watch_system {
            self.start_hooks(control)
        } else {
            Ok(())
        };
        if started.is_err() {
            self.shared.set_watching(false);
        }
        started
    }

    #[cfg(target_os = "windows")]
    fn start_hooks(&self, control: &mut Control) -> AppResult<()> {
        control.hooks = Some(crate::hook::HookLoop::start(
            Arc::clone(&self.shared),
            self.tuning,
        )?);
        Ok(())
    }

    #[cfg(not(target_os = "windows"))]
    fn start_hooks(&self, _control: &mut Control) -> AppResult<()> {
        Err(dictation_types::AppError::unsupported(
            "watching the keyboard with low-level hooks works only on Windows",
        ))
    }

    /// Clears watching state and removes the delivery handle so the caller can join it after
    /// dropping the control lock (a listener may call back into `control`).
    fn take_all(&self, control: &mut Control) -> Option<Delivery> {
        self.shared.set_watching(false);
        let delivery = control.delivery.take();
        *lock(&self.shared.sender) = None;
        delivery
    }

    fn take_capture(&self, control: &mut Control) -> Option<Delivery> {
        *lock(&self.shared.capture) = None;
        let delivery = control.capture_delivery.take();
        *lock(&self.shared.capture_sender) = None;
        if control.delivery.is_none() {
            self.shared.set_watching(false);
        }
        delivery
    }
}

impl HotkeySource for WindowsHotkeySource {
    fn register(&self, binding: HotkeyBinding) -> AppResult<()> {
        self.shared.change(|matcher| matcher.register(binding))
    }

    fn unregister(&self, id: &ShortcutId) -> AppResult<bool> {
        Ok(self.shared.change(|matcher| matcher.unregister(id)))
    }

    fn clear(&self) -> AppResult<()> {
        self.shared.change(ShortcutMatcher::clear);
        Ok(())
    }

    fn list_bindings(&self) -> AppResult<Vec<HotkeyBinding>> {
        Ok(lock(&self.shared.matcher).bindings())
    }

    fn listen(&self, listener: ShortcutListener) -> AppResult<()> {
        let old_capture = {
            let mut control = lock(&self.control);
            let old_capture = if control.capture_delivery.is_some() {
                #[cfg(target_os = "windows")]
                drop(control.hooks.take());
                self.take_capture(&mut control)
            } else {
                None
            };
            let start = !self.shared.is_watching();
            if start {
                #[cfg(target_os = "windows")]
                drop(control.hooks.take());
                self.shared.interrupt(now_ms());
            }
            if control.delivery.is_some() {
                if let Some(sender) = lock(&self.shared.sender).as_ref() {
                    let _ = sender.send(Message::Replace(listener));
                }
            } else {
                let (delivery, sender) = Delivery::start("shortcut-delivery", listener)?;
                *lock(&self.shared.sender) = Some(sender);
                control.delivery = Some(delivery);
            }
            if start && let Err(err) = self.start_watching(&mut control) {
                let delivery = self.take_all(&mut control);
                drop(control);
                if let Some(old_capture) = old_capture {
                    old_capture.finish();
                }
                if let Some(delivery) = delivery {
                    delivery.finish();
                }
                return Err(err);
            }
            old_capture
        };
        if let Some(old_capture) = old_capture {
            old_capture.finish();
        }
        Ok(())
    }

    fn stop_listening(&self) -> AppResult<()> {
        let delivery = {
            let mut control = lock(&self.control);
            if control.capture_delivery.is_none() {
                #[cfg(target_os = "windows")]
                drop(control.hooks.take());
            }
            self.shared.interrupt(now_ms());
            let delivery = control.delivery.take();
            *lock(&self.shared.sender) = None;
            if control.capture_delivery.is_none() {
                self.shared.set_watching(false);
            }
            delivery
        };
        if let Some(delivery) = delivery {
            delivery.finish();
        }
        Ok(())
    }

    fn start_key_capture(&self, listener: KeyCaptureListener) -> AppResult<()> {
        let old_shortcut = {
            let mut control = lock(&self.control);
            let old_shortcut = if control.delivery.is_some() {
                #[cfg(target_os = "windows")]
                drop(control.hooks.take());
                self.shared.interrupt(now_ms());
                self.take_all(&mut control)
            } else {
                None
            };
            let start = !self.shared.is_watching() || lock(&self.shared.capture).is_none();
            if start {
                #[cfg(target_os = "windows")]
                drop(control.hooks.take());
            }
            *lock(&self.shared.capture) = Some(KeyCaptureState::new());
            if control.capture_delivery.is_some() {
                if let Some(sender) = lock(&self.shared.capture_sender).as_ref() {
                    let _ = sender.send(Message::Replace(listener));
                }
            } else {
                let (delivery, sender) = Delivery::start("shortcut-capture-delivery", listener)?;
                *lock(&self.shared.capture_sender) = Some(sender);
                control.capture_delivery = Some(delivery);
            }
            if start && let Err(err) = self.start_watching(&mut control) {
                let delivery = self.take_capture(&mut control);
                drop(control);
                if let Some(old_shortcut) = old_shortcut {
                    old_shortcut.finish();
                }
                if let Some(delivery) = delivery {
                    delivery.finish();
                }
                return Err(err);
            }
            old_shortcut
        };
        if let Some(old_shortcut) = old_shortcut {
            old_shortcut.finish();
        }
        Ok(())
    }

    fn stop_key_capture(&self) -> AppResult<()> {
        let delivery = {
            let mut control = lock(&self.control);
            if control.capture_delivery.is_some() || lock(&self.shared.capture).is_some() {
                #[cfg(target_os = "windows")]
                drop(control.hooks.take());
            }
            self.take_capture(&mut control)
        };
        if let Some(delivery) = delivery {
            delivery.finish();
        }
        Ok(())
    }
}

impl Drop for WindowsHotkeySource {
    fn drop(&mut self) {
        let _ = self.stop_key_capture();
        let _ = self.stop_listening();
    }
}
