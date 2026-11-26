use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use dictation_api::{HotkeySource, ShortcutListener};
use dictation_types::{AppError, AppResult, HotkeyBinding, HotkeyNotice, ShortcutId};

use crate::clock::now_ms;
use crate::config::{PlatformConfig, WaylandTuning};
use crate::delivery::{Delivery, Message};
use crate::wayland::trigger::{PortalShortcutInfo, PortalShortcutState, PortalShortcutUpdate};

#[cfg(target_os = "linux")]
use std::time::Duration;

#[cfg(target_os = "linux")]
use crate::session::{DisplayServer, current_display_server};
#[cfg(target_os = "linux")]
use crate::wayland::portal::PortalEndpoint;
#[cfg(target_os = "linux")]
use crate::wayland::portal_shortcuts::probe_global_shortcuts;
#[cfg(target_os = "linux")]
use crate::wayland::portal_watcher::{PortalShortcutsWatcher, PortalSync};
#[cfg(target_os = "linux")]
use crate::wayland::trigger::BindSpec;

#[cfg(target_os = "linux")]
type ShortcutDescription = Arc<dyn Fn(&ShortcutId) -> String + Send + Sync>;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Shared state between callers of [`WaylandHotkeySource`] and the portal D-Bus watcher thread.
/// Notices are queued while `state` is locked so they reach the delivery thread in strict order.
pub(crate) struct Shared {
    state: Mutex<PortalShortcutState>,
    sender: Mutex<Option<Sender<Message<HotkeyNotice>>>>,
    /// Cleared before `WatchingStopped` is queued so a listener that calls `listen` again upon
    /// hearing it starts a fresh portal session.
    watching: AtomicBool,
    #[cfg(target_os = "linux")]
    sync: Mutex<Option<PortalSync>>,
    #[cfg(target_os = "linux")]
    description: Mutex<Option<ShortcutDescription>>,
}

impl Shared {
    fn new() -> Self {
        Self {
            state: Mutex::new(PortalShortcutState::new()),
            sender: Mutex::new(None),
            watching: AtomicBool::new(false),
            #[cfg(target_os = "linux")]
            sync: Mutex::new(None),
            #[cfg(target_os = "linux")]
            description: Mutex::new(None),
        }
    }

    fn set_watching(&self, watching: bool) {
        self.watching.store(watching, Ordering::Release);
    }

    fn is_watching(&self) -> bool {
        self.watching.load(Ordering::Acquire)
    }

    pub(crate) fn handle_activated(&self, id: &str, timestamp_ms: u64) {
        let mut state = lock(&self.state);
        let events = state.on_activated(id, timestamp_ms);
        self.queue(events.into_iter().map(HotkeyNotice::Shortcut));
    }

    pub(crate) fn handle_deactivated(&self, id: &str, timestamp_ms: u64) {
        let mut state = lock(&self.state);
        let event = state.on_deactivated(id, timestamp_ms);
        self.queue(event.map(HotkeyNotice::Shortcut));
    }

    pub(crate) fn handle_shortcuts_changed(
        &self,
        updates: &[PortalShortcutUpdate],
        timestamp_ms: u64,
    ) {
        let mut state = lock(&self.state);
        let event = state.apply_portal_shortcuts(updates, timestamp_ms);
        self.queue(event.map(HotkeyNotice::Shortcut));
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn mark_all_portal_active(&self) {
        lock(&self.state).mark_all_portal_active();
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn bind_specs(&self) -> Vec<BindSpec> {
        let describe = lock(&self.description).clone();
        lock(&self.state).bind_specs(describe.as_deref())
    }

    pub(crate) fn interrupt(&self, timestamp_ms: u64) {
        let mut state = lock(&self.state);
        let event = state.interrupt(timestamp_ms);
        self.queue(event.map(HotkeyNotice::Shortcut));
    }

    pub(crate) fn watching_stopped(&self, timestamp_ms: u64) {
        let mut state = lock(&self.state);
        self.set_watching(false);
        #[cfg(target_os = "linux")]
        {
            *lock(&self.sync) = None;
        }
        let event = state.interrupt(timestamp_ms);
        self.queue(
            event
                .map(HotkeyNotice::Shortcut)
                .into_iter()
                .chain([HotkeyNotice::WatchingStopped]),
        );
    }

    #[cfg(target_os = "linux")]
    fn sync_portal(&self, tuning: WaylandTuning) -> AppResult<()> {
        let handle = lock(&self.sync).clone();
        if let Some(sync) = handle {
            let timeout = Duration::from_millis(
                tuning
                    .portal_connect_timeout_ms
                    .saturating_add(tuning.portal_authorization_timeout_ms),
            );
            sync.rebind(timeout)?;
        }
        Ok(())
    }

    #[cfg(not(target_os = "linux"))]
    fn sync_portal(&self, _tuning: WaylandTuning) -> AppResult<()> {
        Ok(())
    }

    fn queue(&self, notices: impl IntoIterator<Item = HotkeyNotice>) {
        if let Some(sender) = lock(&self.sender).as_ref() {
            for notice in notices {
                let _ = sender.send(Message::Notice(notice));
            }
        }
    }
}

#[derive(Default)]
struct Control {
    #[cfg(target_os = "linux")]
    watcher: Option<PortalShortcutsWatcher>,
    delivery: Option<Delivery>,
}

/// Global shortcuts on Linux Wayland sessions via `org.freedesktop.portal.GlobalShortcuts`.
///
/// Desktop portals only accept keyboard combinations allowed by the compositor and reject
/// standalone modifiers, double-tap shortcuts, mouse side buttons, `Fn`, `CapsLock`, and bare
/// `Escape` at registration time. Portal authorization state cannot be queried ahead of time;
/// construction only checks that the portal interface exists and fails with
/// [`dictation_types::ErrorKind::Unsupported`] when it does not.
pub struct WaylandHotkeySource {
    shared: Arc<Shared>,
    watch_system: bool,
    tuning: WaylandTuning,
    #[cfg(target_os = "linux")]
    endpoint: PortalEndpoint,
    control: Mutex<Control>,
}

impl WaylandHotkeySource {
    /// Creates a Wayland shortcut source using the bundled package configuration.
    ///
    /// Fails with [`dictation_types::ErrorKind::Unsupported`] outside a Wayland session, on
    /// non-Linux systems, or when `org.freedesktop.portal.GlobalShortcuts` is unavailable.
    pub fn new() -> AppResult<Self> {
        let config = PlatformConfig::bundled()?;
        Self::with_tuning(config.wayland)
    }

    pub fn with_tuning(tuning: WaylandTuning) -> AppResult<Self> {
        tuning.validate()?;
        #[cfg(target_os = "linux")]
        {
            match current_display_server() {
                DisplayServer::X11 => {
                    return Err(AppError::unsupported(
                        "Wayland global shortcuts are not supported in an X11 session",
                    ));
                }
                DisplayServer::Unknown => {
                    return Err(AppError::unsupported(
                        "no Wayland display session is available",
                    ));
                }
                DisplayServer::Wayland => {}
            }
            let endpoint = PortalEndpoint::default_desktop();
            probe_global_shortcuts(
                &endpoint,
                Duration::from_millis(tuning.portal_connect_timeout_ms),
            )?;
            Ok(Self {
                shared: Arc::new(Shared::new()),
                watch_system: true,
                tuning,
                endpoint,
                control: Mutex::new(Control::default()),
            })
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = tuning;
            Err(AppError::unsupported(
                "Wayland global shortcuts are only supported on Linux",
            ))
        }
    }

    /// Connects explicitly to a named D-Bus portal service (optionally on a private bus address)
    /// without inspecting session display environment variables, for integration tests.
    #[cfg(target_os = "linux")]
    pub fn for_portal(
        bus_address: Option<String>,
        destination: impl Into<String>,
        tuning: WaylandTuning,
    ) -> AppResult<Self> {
        tuning.validate()?;
        let destination = destination.into();
        if destination.trim().is_empty() {
            return Err(AppError::validation(
                "portal D-Bus destination must not be empty",
            ));
        }
        let endpoint = PortalEndpoint::custom(bus_address, destination);
        probe_global_shortcuts(
            &endpoint,
            Duration::from_millis(tuning.portal_connect_timeout_ms),
        )?;
        Ok(Self {
            shared: Arc::new(Shared::new()),
            watch_system: true,
            tuning,
            endpoint,
            control: Mutex::new(Control::default()),
        })
    }

    /// A source that never connects to D-Bus: portal events enter only through the `handle_*`
    /// methods so validation, lifecycle and delivery can be tested on any OS.
    pub fn unwatched() -> Self {
        Self {
            shared: Arc::new(Shared::new()),
            watch_system: false,
            tuning: PlatformConfig::bundled()
                .expect("bundled Linux configuration must be valid")
                .wayland,
            #[cfg(target_os = "linux")]
            endpoint: PortalEndpoint::default_desktop(),
            control: Mutex::new(Control::default()),
        }
    }

    /// Feeds one `Activated` signal into the state machine, for tests without a portal service.
    pub fn handle_activated(&self, id: &str, timestamp_ms: u64) {
        self.shared.handle_activated(id, timestamp_ms);
    }

    /// Feeds one `Deactivated` signal into the state machine, for tests without a portal service.
    pub fn handle_deactivated(&self, id: &str, timestamp_ms: u64) {
        self.shared.handle_deactivated(id, timestamp_ms);
    }

    /// Feeds one `ShortcutsChanged` update into the state machine, for tests without a portal.
    pub fn handle_shortcuts_changed(&self, updates: &[PortalShortcutUpdate], timestamp_ms: u64) {
        self.shared.handle_shortcuts_changed(updates, timestamp_ms);
    }

    /// Simulates a `Session::Closed` event: interrupts any press in progress and delivers
    /// [`HotkeyNotice::WatchingStopped`].
    pub fn handle_session_closed(&self) {
        self.shared.watching_stopped(now_ms());
    }

    pub fn is_listening(&self) -> bool {
        let control = lock(&self.control);
        control.delivery.is_some() && self.shared.is_watching()
    }

    /// Returns the portal-side status (including latest desktop trigger descriptions) of every
    /// currently registered shortcut.
    pub fn portal_shortcuts(&self) -> Vec<PortalShortcutInfo> {
        lock(&self.shared.state).portal_shortcuts()
    }

    /// Supplies localized descriptions sent to `org.freedesktop.portal.GlobalShortcuts` for each
    /// shortcut ID. Evaluated on each bind so UI language changes take effect on later binds.
    pub fn set_shortcut_description(
        &self,
        describe: impl Fn(&ShortcutId) -> String + Send + Sync + 'static,
    ) {
        #[cfg(target_os = "linux")]
        {
            *lock(&self.shared.description) = Some(Arc::new(describe));
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = describe;
        }
    }

    fn start_watching(&self, control: &mut Control) -> AppResult<()> {
        self.shared.set_watching(true);
        let started = if self.watch_system {
            self.start_watcher(control)
        } else {
            Ok(())
        };
        if started.is_err() {
            self.shared.set_watching(false);
        }
        started
    }

    #[cfg(target_os = "linux")]
    fn start_watcher(&self, control: &mut Control) -> AppResult<()> {
        let (watcher, sync) = PortalShortcutsWatcher::start(
            Arc::clone(&self.shared),
            self.endpoint.clone(),
            self.tuning,
        )?;
        *lock(&self.shared.sync) = Some(sync);
        control.watcher = Some(watcher);
        Ok(())
    }

    #[cfg(not(target_os = "linux"))]
    fn start_watcher(&self, _control: &mut Control) -> AppResult<()> {
        Err(AppError::unsupported(
            "Wayland global shortcuts are only supported on Linux",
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
}

impl HotkeySource for WaylandHotkeySource {
    fn register(&self, binding: HotkeyBinding) -> AppResult<()> {
        let needs_rebind = {
            let mut state = lock(&self.shared.state);
            let (needs_rebind, interrupted) = state.register(binding, now_ms())?;
            self.shared.queue(interrupted.map(HotkeyNotice::Shortcut));
            needs_rebind
        };
        if needs_rebind {
            self.shared.sync_portal(self.tuning)?;
        }
        Ok(())
    }

    fn unregister(&self, id: &ShortcutId) -> AppResult<bool> {
        let removed = {
            let mut state = lock(&self.shared.state);
            let (removed, interrupted) = state.unregister(id, now_ms());
            self.shared.queue(interrupted.map(HotkeyNotice::Shortcut));
            removed
        };
        if removed {
            self.shared.sync_portal(self.tuning)?;
        }
        Ok(removed)
    }

    fn clear(&self) -> AppResult<()> {
        let had_any = {
            let mut state = lock(&self.shared.state);
            let (had_any, interrupted) = state.clear(now_ms());
            self.shared.queue(interrupted.map(HotkeyNotice::Shortcut));
            had_any
        };
        if had_any {
            self.shared.sync_portal(self.tuning)?;
        }
        Ok(())
    }

    fn list_bindings(&self) -> AppResult<Vec<HotkeyBinding>> {
        Ok(lock(&self.shared.state).bindings())
    }

    fn listen(&self, listener: ShortcutListener) -> AppResult<()> {
        let mut control = lock(&self.control);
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
        if start && let Err(err) = self.start_watching(&mut control) {
            let delivery = self.take_all(&mut control);
            drop(control);
            if let Some(delivery) = delivery {
                delivery.finish();
            }
            return Err(err);
        }
        Ok(())
    }

    fn stop_listening(&self) -> AppResult<()> {
        let delivery = {
            let mut control = lock(&self.control);
            #[cfg(target_os = "linux")]
            {
                *lock(&self.shared.sync) = None;
                drop(control.watcher.take());
            }
            self.shared.interrupt(now_ms());
            self.take_all(&mut control)
        };
        if let Some(delivery) = delivery {
            delivery.finish();
        }
        Ok(())
    }
}

impl Drop for WaylandHotkeySource {
    fn drop(&mut self) {
        let _ = self.stop_listening();
    }
}
