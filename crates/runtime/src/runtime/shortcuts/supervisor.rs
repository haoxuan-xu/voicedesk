use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use dictation_api::{HotkeySource, KeyCaptureListener};
use dictation_types::{
    AppError, AppResult, ErrorKind, HotkeyBinding, HotkeyNotice, HotkeyTriggerMode, KeyCode,
    PermissionKind, ShortcutId, ShortcutState,
};
use pipeline::CancelHandle;

use super::SupervisorCommand;
use crate::ShortcutRecoveryConfig;
use crate::runtime::{CANCEL_SHORTCUT, Command, RuntimeEvent, RuntimeListener, cancel};

enum WatchOutcome {
    All(Vec<HotkeyBinding>),
    Partial {
        watched: Vec<HotkeyBinding>,
        error: AppError,
    },
    Failed(AppError),
}

struct RecoveryState {
    next_attempt: Instant,
    delay: Duration,
    notified_stopped: bool,
}

pub(super) struct ShortcutSupervisor {
    hotkeys: Arc<dyn HotkeySource>,
    worker_commands: Sender<Command>,
    supervisor_commands: Sender<SupervisorCommand>,
    processing: Arc<AtomicBool>,
    cancel: Arc<Mutex<Option<CancelHandle>>>,
    listener: Arc<RuntimeListener>,
    paused_flag: Arc<AtomicBool>,
    overlay_escape_flag: Arc<AtomicBool>,
    /// True while global shortcut watching is intentionally paused (such as during shortcut
    /// recording in settings).
    paused: bool,
    /// True while raw keyboard capture for shortcut recording is active on `hotkeys`.
    capturing: bool,
    desired_bindings: Option<Vec<HotkeyBinding>>,
    /// The shortcuts currently being watched; `None` once watching them failed or stopped.
    watched: Option<Vec<HotkeyBinding>>,
    /// True while a dictation recording or processing step wants bare `Escape` registered.
    dictation_escape_wanted: bool,
    /// True while a visible floating overlay wants bare `Escape` registered to dismiss it.
    overlay_escape_wanted: bool,
    /// Whether bare `Escape` was actually registered on the active watcher.
    escape_watched: bool,
    /// Incremented whenever listening restarts or pauses so stale `WatchingStopped` notices from
    /// an earlier listener session are ignored.
    watch_generation: u64,
    recovery_config: ShortcutRecoveryConfig,
    /// Scheduled automatic re-listen after the system stops watching shortcuts.
    recovery: Option<RecoveryState>,
}

impl ShortcutSupervisor {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        hotkeys: Arc<dyn HotkeySource>,
        worker_commands: Sender<Command>,
        supervisor_commands: Sender<SupervisorCommand>,
        processing: Arc<AtomicBool>,
        cancel: Arc<Mutex<Option<CancelHandle>>>,
        listener: Arc<RuntimeListener>,
        paused_flag: Arc<AtomicBool>,
        overlay_escape_flag: Arc<AtomicBool>,
        recovery_config: ShortcutRecoveryConfig,
    ) -> Self {
        Self {
            hotkeys,
            worker_commands,
            supervisor_commands,
            processing,
            cancel,
            listener,
            paused_flag,
            overlay_escape_flag,
            paused: false,
            capturing: false,
            desired_bindings: None,
            watched: None,
            dictation_escape_wanted: false,
            overlay_escape_wanted: false,
            escape_watched: false,
            watch_generation: 0,
            recovery_config,
            recovery: None,
        }
    }

    pub(super) fn run(mut self, received: Receiver<SupervisorCommand>) {
        loop {
            match self.recovery.as_ref() {
                Some(recovery) => {
                    let wait = recovery
                        .next_attempt
                        .saturating_duration_since(Instant::now());
                    match received.recv_timeout(wait) {
                        Ok(command) => self.handle_command(command),
                        Err(RecvTimeoutError::Timeout) => self.attempt_recovery(),
                        Err(RecvTimeoutError::Disconnected) => break,
                    }
                }
                None => match received.recv() {
                    Ok(command) => self.handle_command(command),
                    Err(_) => break,
                },
            }
        }
    }

    fn handle_command(&mut self, command: SupervisorCommand) {
        match command {
            SupervisorCommand::SetBindings(bindings) => self.set_bindings(bindings),
            SupervisorCommand::Sync(ack) => {
                let _ = ack.send(());
            }
            SupervisorCommand::Pause(reply) => {
                let _ = reply.send(self.pause());
            }
            SupervisorCommand::Resume(reply) => {
                let _ = reply.send(self.resume());
            }
            SupervisorCommand::StartKeyCapture(listener, reply) => {
                let _ = reply.send(self.start_key_capture(listener));
            }
            SupervisorCommand::StopKeyCapture(reply) => {
                let _ = reply.send(self.stop_key_capture());
            }
            SupervisorCommand::StopKeyCaptureOnly(reply) => {
                let _ = reply.send(self.stop_key_capture_only());
            }
            SupervisorCommand::WatchEscape(ack) => {
                self.dictation_escape_wanted = true;
                self.sync_escape();
                let _ = ack.send(());
            }
            SupervisorCommand::UnwatchEscape => {
                self.dictation_escape_wanted = false;
                self.sync_escape();
            }
            SupervisorCommand::SetOverlayEscape(wanted) => {
                self.overlay_escape_wanted = wanted;
                self.sync_escape();
            }
            SupervisorCommand::WatchingStopped(generation) => {
                self.on_watching_stopped(generation);
            }
        }
    }

    fn set_bindings(&mut self, bindings: Vec<HotkeyBinding>) {
        self.desired_bindings = Some(bindings.clone());
        self.recovery = None;
        if self.paused || self.watched.as_ref() == Some(&bindings) {
            return;
        }
        if let Err(error) = self.apply_watch(&bindings) {
            (self.listener)(&RuntimeEvent::Failed(error));
        }
    }

    fn apply_watch(&mut self, bindings: &[HotkeyBinding]) -> AppResult<()> {
        self.escape_watched = false;
        match self.watch_shortcuts(bindings) {
            WatchOutcome::All(watched) => {
                self.mark_watched(watched);
                Ok(())
            }
            WatchOutcome::Partial { watched, error } => {
                self.mark_watched(watched);
                Err(error)
            }
            WatchOutcome::Failed(error) => {
                self.watched = None;
                Err(error)
            }
        }
    }

    fn wants_escape(&self) -> bool {
        self.dictation_escape_wanted || self.overlay_escape_wanted
    }

    fn sync_escape(&mut self) {
        if self.wants_escape() {
            if !self.paused && self.watched.is_some() && !self.escape_watched {
                self.watch_escape();
            }
        } else {
            self.unwatch_escape();
        }
    }

    fn mark_watched(&mut self, watched: Vec<HotkeyBinding>) {
        self.watched = Some(watched);
        if self.wants_escape() {
            self.watch_escape();
        }
    }

    fn watch_shortcuts(&mut self, bindings: &[HotkeyBinding]) -> WatchOutcome {
        let hotkeys = &self.hotkeys;
        if let Err(error) = hotkeys.clear() {
            log::error!(
                target: "runtime::shortcuts",
                "Could not clear global shortcuts (kind={}): {error}",
                error.kind.code()
            );
            return WatchOutcome::Failed(error);
        }
        let mut first_error: Option<AppError> = None;
        let mut registered = Vec::with_capacity(bindings.len());
        for binding in bindings {
            match hotkeys.register(binding.clone()) {
                Ok(()) => registered.push(binding.clone()),
                Err(error) => {
                    log::error!(
                        target: "runtime::shortcuts",
                        "Could not register shortcut '{}' (kind={}): {error}",
                        binding.id,
                        error.kind.code()
                    );
                    if first_error.is_none() {
                        first_error = Some(error);
                    }
                }
            }
        }
        if !bindings.is_empty() && registered.is_empty() {
            return WatchOutcome::Failed(
                first_error.expect("empty registered set implies a register error"),
            );
        }
        self.watch_generation = self.watch_generation.wrapping_add(1);
        let generation = self.watch_generation;
        let commands = self.worker_commands.clone();
        let supervisor = self.supervisor_commands.clone();
        let processing = Arc::clone(&self.processing);
        let cancel_handle = Arc::clone(&self.cancel);
        let overlay_escape = Arc::clone(&self.overlay_escape_flag);
        let listener = Arc::clone(&self.listener);
        let listen_result = hotkeys.listen(Box::new(move |notice| match notice {
            HotkeyNotice::Shortcut(event) if event.binding_id.as_str() == CANCEL_SHORTCUT => {
                if event.state == ShortcutState::Pressed {
                    cancel(&processing, &cancel_handle, &commands);
                    if overlay_escape.load(Ordering::SeqCst) {
                        listener(&RuntimeEvent::DismissRequested);
                    }
                }
            }
            HotkeyNotice::Shortcut(_) if processing.load(Ordering::SeqCst) => {}
            HotkeyNotice::Shortcut(event) => {
                let _ = commands.send(Command::Shortcut(event));
            }
            HotkeyNotice::WatchingStopped => {
                let _ = supervisor.send(SupervisorCommand::WatchingStopped(generation));
            }
        }));
        match listen_result {
            Ok(()) => match first_error {
                Some(error) => WatchOutcome::Partial {
                    watched: registered,
                    error,
                },
                None => WatchOutcome::All(registered),
            },
            Err(error) => {
                log::error!(
                    target: "runtime::shortcuts",
                    "Global shortcut listener failed to start (kind={}): {error}",
                    error.kind.code()
                );
                if error.kind == ErrorKind::Hotkey
                    && let Ok(remaining) = hotkeys.list_bindings()
                    && remaining.len() < registered.len()
                {
                    return WatchOutcome::Partial {
                        watched: remaining,
                        error,
                    };
                }
                WatchOutcome::Failed(error)
            }
        }
    }

    /// Stops watching global shortcuts while the user records a new binding so existing shortcuts
    /// neither trigger dictation nor swallow keys bound as combinations.
    fn pause(&mut self) -> AppResult<()> {
        if self.paused {
            return Ok(());
        }
        self.hotkeys.stop_listening()?;
        self.paused = true;
        self.paused_flag.store(true, Ordering::SeqCst);
        self.watch_generation = self.watch_generation.wrapping_add(1);
        self.watched = None;
        self.recovery = None;
        self.dictation_escape_wanted = false;
        self.escape_watched = false;
        let _ = self.worker_commands.send(Command::CancelRecording);
        Ok(())
    }

    /// Resumes watching global shortcuts using the latest configured bindings.
    fn resume(&mut self) -> AppResult<()> {
        if self.capturing {
            self.capturing = false;
            let _ = self.hotkeys.stop_key_capture();
        }
        if !self.paused {
            return Ok(());
        }
        self.paused = false;
        self.paused_flag.store(false, Ordering::SeqCst);
        self.recovery = None;
        let Some(bindings) = self.desired_bindings.clone() else {
            return Ok(());
        };
        self.apply_watch(&bindings)
    }

    /// Pauses global shortcuts and starts raw key capture for shortcut recording. If starting
    /// capture fails, global shortcuts remain paused so the caller can fall back or stop cleanly.
    fn start_key_capture(&mut self, listener: KeyCaptureListener) -> AppResult<()> {
        self.pause()?;
        self.hotkeys.start_key_capture(listener)?;
        self.capturing = true;
        Ok(())
    }

    /// Stops raw key capture and resumes watching global shortcuts with the latest bindings.
    fn stop_key_capture(&mut self) -> AppResult<()> {
        let stop_result = self.stop_key_capture_only();
        let resume_result = self.resume();
        stop_result.and(resume_result)
    }

    /// Stops raw key capture while leaving global shortcuts paused.
    fn stop_key_capture_only(&mut self) -> AppResult<()> {
        if self.capturing {
            self.capturing = false;
            self.hotkeys.stop_key_capture()
        } else {
            Ok(())
        }
    }

    fn on_watching_stopped(&mut self, generation: u64) {
        if generation != self.watch_generation || self.paused {
            return;
        }
        self.watched = None;
        self.escape_watched = false;
        let has_bindings = self
            .desired_bindings
            .as_ref()
            .is_some_and(|bindings| !bindings.is_empty());
        if !has_bindings {
            (self.listener)(&RuntimeEvent::ShortcutsStopped);
            return;
        }
        let delay = Duration::from_millis(self.recovery_config.initial_delay_ms);
        self.recovery = Some(RecoveryState {
            next_attempt: Instant::now() + delay,
            delay,
            notified_stopped: false,
        });
    }

    fn attempt_recovery(&mut self) {
        if self.paused {
            self.recovery = None;
            return;
        }
        let Some(mut recovery) = self.recovery.take() else {
            return;
        };
        let Some(bindings) = self.desired_bindings.clone() else {
            return;
        };
        if bindings.is_empty() {
            return;
        }
        self.escape_watched = false;
        match self.watch_shortcuts(&bindings) {
            WatchOutcome::All(watched) => {
                self.mark_watched(watched);
                if recovery.notified_stopped {
                    log::info!(target: "runtime::shortcuts", "Global shortcut watching recovered");
                }
            }
            WatchOutcome::Partial { watched, error } => {
                self.mark_watched(watched);
                if recovery.notified_stopped {
                    log::warn!(
                        target: "runtime::shortcuts",
                        "Global shortcut watching recovered with binding error (kind={}): {error}",
                        error.kind.code()
                    );
                }
                (self.listener)(&RuntimeEvent::Failed(error));
            }
            WatchOutcome::Failed(error) => {
                self.watched = None;
                match error.kind {
                    ErrorKind::PermissionDenied(Some(PermissionKind::PortalGlobalShortcuts)) => {
                        (self.listener)(&RuntimeEvent::Failed(error));
                    }
                    ErrorKind::Unsupported | ErrorKind::Validation => {
                        if !recovery.notified_stopped {
                            (self.listener)(&RuntimeEvent::ShortcutsStopped);
                        }
                    }
                    _ => {
                        if !recovery.notified_stopped {
                            recovery.notified_stopped = true;
                            (self.listener)(&RuntimeEvent::ShortcutsStopped);
                        }
                        let max_delay = Duration::from_millis(self.recovery_config.max_delay_ms);
                        recovery.delay = recovery.delay.saturating_mul(2).min(max_delay);
                        recovery.next_attempt = Instant::now() + recovery.delay;
                        self.recovery = Some(recovery);
                    }
                }
            }
        }
    }

    fn watch_escape(&mut self) {
        let escape = HotkeyBinding::combination(
            ShortcutId::new(CANCEL_SHORTCUT),
            Vec::new(),
            KeyCode::Escape,
            HotkeyTriggerMode::ToggleOnPress,
        );
        self.escape_watched = self
            .hotkeys
            .register(escape)
            .inspect_err(|err| {
                log::warn!(
                    target: "runtime::shortcuts",
                    "Escape cancel shortcut could not be watched (kind={}): {err}",
                    err.kind.code()
                );
            })
            .is_ok();
    }

    fn unwatch_escape(&mut self) {
        if std::mem::take(&mut self.escape_watched) {
            let _ = self.hotkeys.unregister(&ShortcutId::new(CANCEL_SHORTCUT));
        }
    }
}
