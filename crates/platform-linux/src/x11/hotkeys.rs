use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use dictation_api::{HotkeySource, KeyCaptureListener, ShortcutListener};
use dictation_types::{
    AppError, AppResult, HotkeyBinding, HotkeyNotice, KeyCaptureNotice, ShortcutId,
};

use crate::clock::now_ms;
use crate::config::{PlatformConfig, X11Tuning};
use crate::delivery::{Delivery, Message};
use crate::x11::input::{Disposition, InputEvent, InputKind};
use crate::x11::key_capture::KeyCaptureState;
use crate::x11::keys::X11Keycode;
use crate::x11::shortcut_matcher::ShortcutMatcher;
use crate::x11::suppression::{KeyDirection, SyntheticKeySuppression};

#[cfg(target_os = "linux")]
use crate::session::{DisplayServer, current_display_server};
#[cfg(target_os = "linux")]
use crate::x11::grabs::{GrabPlan, ModifierMap};
#[cfg(target_os = "linux")]
use crate::x11::keys::X11Button;
#[cfg(target_os = "linux")]
use crate::x11::shortcut_matcher::KeyState;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Shared state between callers of [`X11HotkeySource`] and the X11 watcher thread. Notices are
/// queued while `matcher` is locked so they reach the delivery thread in strict order.
pub(crate) struct Shared {
    matcher: Mutex<ShortcutMatcher>,
    capture: Mutex<Option<KeyCaptureState>>,
    sender: Mutex<Option<Sender<Message<HotkeyNotice>>>>,
    capture_sender: Mutex<Option<Sender<Message<KeyCaptureNotice>>>>,
    /// Cleared before `WatchingStopped` is queued so a listener that calls `listen` again upon
    /// hearing it starts a fresh watcher.
    watching: AtomicBool,
    suppression: Arc<SyntheticKeySuppression>,
    suppression_window_ms: u64,
    #[cfg(target_os = "linux")]
    sync: Mutex<Option<crate::x11::watcher::WatcherSync>>,
}

impl Shared {
    fn new(
        matcher: ShortcutMatcher,
        suppression: Arc<SyntheticKeySuppression>,
        suppression_window_ms: u64,
    ) -> Self {
        Self {
            matcher: Mutex::new(matcher),
            capture: Mutex::new(None),
            sender: Mutex::new(None),
            capture_sender: Mutex::new(None),
            watching: AtomicBool::new(false),
            suppression,
            suppression_window_ms,
            #[cfg(target_os = "linux")]
            sync: Mutex::new(None),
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

    pub(crate) fn handle(&self, input: InputEvent) -> Disposition {
        let suppressed = match input.kind {
            InputKind::KeyDown { keycode, .. } => self.suppression.is_suppressed(
                keycode,
                KeyDirection::Down,
                input.timestamp_ms,
                self.suppression_window_ms,
            ),
            InputKind::KeyUp { keycode } => self.suppression.is_suppressed(
                keycode,
                KeyDirection::Up,
                input.timestamp_ms,
                self.suppression_window_ms,
            ),
            _ => false,
        };
        if suppressed {
            return Disposition::PassThrough;
        }
        self.handle_unsuppressed(input)
    }

    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub(crate) fn handle_unsuppressed(&self, input: InputEvent) -> Disposition {
        {
            let mut capture = lock(&self.capture);
            if let Some(state) = capture.as_mut() {
                let (events, disposition) = state.handle(input);
                self.queue_capture(events.into_iter().map(KeyCaptureNotice::Key));
                return disposition;
            }
        }
        let mut matcher = lock(&self.matcher);
        let (events, disposition) = matcher.handle(input);
        self.queue(events.into_iter().map(HotkeyNotice::Shortcut));
        disposition
    }

    pub(crate) fn interrupt(&self, timestamp_ms: u64) {
        let mut matcher = lock(&self.matcher);
        let event = matcher.interrupt(timestamp_ms);
        self.queue(event.map(HotkeyNotice::Shortcut));
    }

    pub(crate) fn watching_stopped(&self, timestamp_ms: u64) {
        {
            let mut capture = lock(&self.capture);
            if capture.take().is_some() {
                self.set_watching(false);
                #[cfg(target_os = "linux")]
                {
                    *lock(&self.sync) = None;
                }
                self.queue_capture([KeyCaptureNotice::CaptureStopped]);
                return;
            }
        }
        let mut matcher = lock(&self.matcher);
        self.set_watching(false);
        #[cfg(target_os = "linux")]
        {
            *lock(&self.sync) = None;
        }
        let event = matcher.interrupt(timestamp_ms);
        self.queue(
            event
                .map(HotkeyNotice::Shortcut)
                .into_iter()
                .chain([HotkeyNotice::WatchingStopped]),
        );
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn set_key_state(&self, state: Option<Box<dyn KeyState>>) {
        lock(&self.matcher).set_key_state(state);
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn grab_plan(&self, modifier_map: &ModifierMap) -> GrabPlan {
        if lock(&self.capture).is_some() {
            return GrabPlan::default();
        }
        lock(&self.matcher).grab_plan(modifier_map)
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn grab_plans_by_binding(
        &self,
        modifier_map: &ModifierMap,
    ) -> Vec<(ShortcutId, GrabPlan)> {
        if lock(&self.capture).is_some() {
            return Vec::new();
        }
        lock(&self.matcher).grab_plans_by_binding(modifier_map)
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn remove_bindings(&self, ids: &[ShortcutId]) {
        self.change(|matcher| {
            for id in ids {
                matcher.unregister(id);
            }
        });
    }

    pub(crate) fn should_swallow_grabbed_key(
        &self,
        keycode: X11Keycode,
        timestamp_ms: u64,
    ) -> bool {
        if lock(&self.capture).is_some() {
            return false;
        }
        if self.suppression.is_suppressed(
            keycode,
            KeyDirection::Down,
            timestamp_ms,
            self.suppression_window_ms,
        ) {
            return false;
        }
        lock(&self.matcher).should_swallow_grabbed_key(keycode)
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn should_swallow_grabbed_button(&self, button: X11Button) -> bool {
        if lock(&self.capture).is_some() {
            return false;
        }
        lock(&self.matcher).should_swallow_grabbed_button(button)
    }

    #[cfg(target_os = "linux")]
    fn sync_grabs(&self) -> AppResult<()> {
        let handle = lock(&self.sync).clone();
        if let Some(sync) = handle {
            sync.sync_grabs()?;
        }
        Ok(())
    }

    #[cfg(not(target_os = "linux"))]
    fn sync_grabs(&self) -> AppResult<()> {
        Ok(())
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
    #[cfg(target_os = "linux")]
    watcher: Option<crate::x11::watcher::X11Watcher>,
    delivery: Option<Delivery>,
    capture_delivery: Option<Delivery>,
}

/// Global shortcuts on Linux X11, watching keyboard and mouse through XInput2 raw events and
/// swallowing bound combinations and mouse side buttons with passive `XGrabKey` / `XGrabButton`
/// grabs (expanded across Caps Lock, Num Lock and Scroll Lock masks).
///
/// Modifier-only shortcuts (single or multi-modifier) and Caps Lock are observed via XInput2 raw
/// events and never swallowed, because grabbing modifiers would break ordinary chords typed into
/// other applications. Consequently, releasing Super or Alt from a modifier-only shortcut may
/// still trigger a desktop overview/launcher or window menu bar if the desktop environment reacts
/// to modifier-only releases.
pub struct X11HotkeySource {
    shared: Arc<Shared>,
    watch_system: bool,
    #[cfg(target_os = "linux")]
    display: Option<String>,
    #[cfg(target_os = "linux")]
    tuning: X11Tuning,
    control: Mutex<Control>,
}

impl X11HotkeySource {
    /// Creates an X11 shortcut source using the bundled package configuration.
    ///
    /// Fails with [`dictation_types::ErrorKind::Unsupported`] outside a native X11 session (for
    /// example on pure Wayland, Wayland with a compatibility X11 server, or non-Linux systems)
    /// or when the X11 server does not expose XInput2.
    pub fn new() -> AppResult<Self> {
        let config = PlatformConfig::bundled()?;
        Self::with_tuning(config.x11)
    }

    pub fn with_tuning(tuning: X11Tuning) -> AppResult<Self> {
        tuning.validate()?;
        #[cfg(target_os = "linux")]
        {
            match current_display_server() {
                DisplayServer::Wayland => {
                    return Err(AppError::unsupported(
                        "X11 global shortcuts are not supported in a Wayland session",
                    ));
                }
                DisplayServer::Unknown => {
                    return Err(AppError::unsupported("no X11 display session is available"));
                }
                DisplayServer::X11 => {}
            }
            crate::x11::watcher::probe_display(None)?;
            let suppression = SyntheticKeySuppression::shared_for_display(None);
            Ok(Self {
                shared: Arc::new(Shared::new(
                    ShortcutMatcher::new(),
                    suppression,
                    tuning.synthetic_key_suppression_ms,
                )),
                watch_system: true,
                display: None,
                tuning,
                control: Mutex::new(Control::default()),
            })
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = tuning;
            Err(AppError::unsupported(
                "X11 global shortcuts are only supported on Linux",
            ))
        }
    }

    /// Connects explicitly to a named X11 display (such as `:99` under Xvfb) without inspecting
    /// session environment variables.
    #[cfg(target_os = "linux")]
    pub fn for_display(display: impl Into<String>, tuning: X11Tuning) -> AppResult<Self> {
        tuning.validate()?;
        let display = display.into();
        if display.trim().is_empty() {
            return Err(AppError::unsupported("X11 display name must not be empty"));
        }
        crate::x11::watcher::probe_display(Some(&display))?;
        let suppression = SyntheticKeySuppression::shared_for_display(Some(&display));
        Ok(Self {
            shared: Arc::new(Shared::new(
                ShortcutMatcher::new(),
                suppression,
                tuning.synthetic_key_suppression_ms,
            )),
            watch_system: true,
            display: Some(display),
            tuning,
            control: Mutex::new(Control::default()),
        })
    }

    /// A source that never connects to an X11 server: events enter only through
    /// [`Self::handle_input`], so delivery, lifecycle and matching can be tested on any OS.
    pub fn unwatched() -> Self {
        let window_ms = PlatformConfig::bundled()
            .expect("bundled Linux configuration must be valid")
            .x11
            .synthetic_key_suppression_ms;
        Self::unwatched_with_suppression(Arc::new(SyntheticKeySuppression::new()), window_ms)
    }

    /// Like [`Self::unwatched`], backed by a caller-supplied [`SyntheticKeySuppression`] and
    /// suppression window for deterministic cross-platform tests.
    pub fn unwatched_with_suppression(
        suppression: Arc<SyntheticKeySuppression>,
        suppression_window_ms: u64,
    ) -> Self {
        Self {
            shared: Arc::new(Shared::new(
                ShortcutMatcher::new(),
                suppression,
                suppression_window_ms,
            )),
            watch_system: false,
            #[cfg(target_os = "linux")]
            display: None,
            #[cfg(target_os = "linux")]
            tuning: PlatformConfig::bundled()
                .expect("bundled Linux configuration must be valid")
                .x11,
            control: Mutex::new(Control::default()),
        }
    }

    /// Feeds one normalized raw input event into the matcher, for tests without an X server.
    pub fn handle_input(&self, input: InputEvent) -> Disposition {
        self.shared.handle(input)
    }

    /// Whether a passive `XGrabKey` hit for `keycode` at `timestamp_ms` would be swallowed rather
    /// than replayed, taking synthetic key suppression into account.
    pub fn should_swallow_grabbed_key(&self, keycode: X11Keycode, timestamp_ms: u64) -> bool {
        self.shared
            .should_swallow_grabbed_key(keycode, timestamp_ms)
    }

    /// Simulates an unexpected X11 disconnect: interrupts any press in progress and delivers
    /// [`HotkeyNotice::WatchingStopped`].
    pub fn watching_stopped(&self) {
        self.shared.watching_stopped(now_ms());
    }

    pub fn is_listening(&self) -> bool {
        let control = lock(&self.control);
        control.delivery.is_some() && self.shared.is_watching()
    }

    fn start_watching(&self, control: &mut Control) -> Result<Option<AppError>, AppError> {
        self.shared.set_watching(true);
        let started = if self.watch_system {
            self.start_watcher(control)
        } else {
            Ok(None)
        };
        if started.is_err() {
            self.shared.set_watching(false);
        }
        started
    }

    #[cfg(target_os = "linux")]
    fn start_watcher(&self, control: &mut Control) -> Result<Option<AppError>, AppError> {
        let (watcher, sync, conflict) = crate::x11::watcher::X11Watcher::start(
            Arc::clone(&self.shared),
            self.display.clone(),
            self.tuning,
        )?;
        *lock(&self.shared.sync) = Some(sync);
        control.watcher = Some(watcher);
        Ok(conflict)
    }

    #[cfg(not(target_os = "linux"))]
    fn start_watcher(&self, _control: &mut Control) -> Result<Option<AppError>, AppError> {
        Err(AppError::unsupported(
            "X11 global shortcuts are only supported on Linux",
        ))
    }

    fn take_all(&self, control: &mut Control) -> Option<Delivery> {
        self.shared.set_watching(false);
        #[cfg(target_os = "linux")]
        {
            *lock(&self.shared.sync) = None;
        }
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
            #[cfg(target_os = "linux")]
            {
                *lock(&self.shared.sync) = None;
            }
        }
        delivery
    }
}

impl HotkeySource for X11HotkeySource {
    fn register(&self, binding: HotkeyBinding) -> AppResult<()> {
        let id = binding.id.clone();
        let previous = self.shared.change(|matcher| {
            let previous = matcher
                .bindings()
                .into_iter()
                .find(|existing| existing.id == id);
            matcher.register(binding).map(|()| previous)
        })?;
        if let Err(err) = self.shared.sync_grabs() {
            self.shared.change(|matcher| match previous {
                Some(old) => {
                    let _ = matcher.register(old);
                }
                None => {
                    matcher.unregister(&id);
                }
            });
            return Err(err);
        }
        Ok(())
    }

    fn unregister(&self, id: &ShortcutId) -> AppResult<bool> {
        let removed = self.shared.change(|matcher| matcher.unregister(id));
        if removed {
            self.shared.sync_grabs()?;
        }
        Ok(removed)
    }

    fn clear(&self) -> AppResult<()> {
        self.shared.change(ShortcutMatcher::clear);
        self.shared.sync_grabs()
    }

    fn list_bindings(&self) -> AppResult<Vec<HotkeyBinding>> {
        Ok(lock(&self.shared.matcher).bindings())
    }

    fn listen(&self, listener: ShortcutListener) -> AppResult<()> {
        let old_capture = {
            let mut control = lock(&self.control);
            let old_capture = if control.capture_delivery.is_some() {
                #[cfg(target_os = "linux")]
                {
                    *lock(&self.shared.sync) = None;
                    drop(control.watcher.take());
                }
                self.take_capture(&mut control)
            } else {
                None
            };
            let start = !self.shared.is_watching();
            if start {
                #[cfg(target_os = "linux")]
                {
                    *lock(&self.shared.sync) = None;
                    drop(control.watcher.take());
                }
                self.shared.interrupt(now_ms());
            }
            if control.delivery.is_some() {
                if let Some(sender) = lock(&self.shared.sender).as_ref() {
                    let _ = sender.send(Message::Replace(listener));
                }
            } else {
                let (delivery, sender) = Delivery::start("linux-shortcut-delivery", listener)?;
                *lock(&self.shared.sender) = Some(sender);
                control.delivery = Some(delivery);
            }
            if start {
                match self.start_watching(&mut control) {
                    Ok(None) => {}
                    Ok(Some(conflict)) => {
                        drop(control);
                        if let Some(old_capture) = old_capture {
                            old_capture.finish();
                        }
                        return Err(conflict);
                    }
                    Err(err) => {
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
                }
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
                #[cfg(target_os = "linux")]
                {
                    *lock(&self.shared.sync) = None;
                    drop(control.watcher.take());
                }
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
                #[cfg(target_os = "linux")]
                {
                    *lock(&self.shared.sync) = None;
                    drop(control.watcher.take());
                }
                self.shared.interrupt(now_ms());
                self.take_all(&mut control)
            } else {
                None
            };
            let start = !self.shared.is_watching() || lock(&self.shared.capture).is_none();
            if start {
                #[cfg(target_os = "linux")]
                {
                    *lock(&self.shared.sync) = None;
                    drop(control.watcher.take());
                }
            }
            *lock(&self.shared.capture) = Some(KeyCaptureState::new());
            if control.capture_delivery.is_some() {
                if let Some(sender) = lock(&self.shared.capture_sender).as_ref() {
                    let _ = sender.send(Message::Replace(listener));
                }
            } else {
                let (delivery, sender) =
                    Delivery::start("linux-shortcut-capture-delivery", listener)?;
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
                #[cfg(target_os = "linux")]
                {
                    *lock(&self.shared.sync) = None;
                    drop(control.watcher.take());
                }
            }
            self.take_capture(&mut control)
        };
        if let Some(delivery) = delivery {
            delivery.finish();
        }
        Ok(())
    }
}

impl Drop for X11HotkeySource {
    fn drop(&mut self) {
        let _ = self.stop_key_capture();
        let _ = self.stop_listening();
    }
}
