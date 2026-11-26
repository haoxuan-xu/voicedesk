mod supervisor;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use dictation_api::{HotkeySource, KeyCaptureListener};
use dictation_types::{AppError, AppResult, HotkeyBinding};
use pipeline::CancelHandle;

use self::supervisor::ShortcutSupervisor;
use super::{Command, RuntimeListener};
use crate::ShortcutRecoveryConfig;

pub(super) enum SupervisorCommand {
    SetBindings(Vec<HotkeyBinding>),
    Sync(Sender<()>),
    Pause(Sender<AppResult<()>>),
    Resume(Sender<AppResult<()>>),
    StartKeyCapture(KeyCaptureListener, Sender<AppResult<()>>),
    StopKeyCapture(Sender<AppResult<()>>),
    StopKeyCaptureOnly(Sender<AppResult<()>>),
    WatchEscape(Sender<()>),
    UnwatchEscape,
    SetOverlayEscape(bool),
    WatchingStopped(u64),
}

/// Handle to the dedicated shortcut supervisor thread.
///
/// Shortcut watching runs on its own thread rather than the dictation worker so pausing,
/// resuming, or updating bindings never waits behind recognition or main-thread text insertion.
#[derive(Clone)]
pub(super) struct ShortcutHandle {
    commands: Sender<SupervisorCommand>,
    paused: Arc<AtomicBool>,
    overlay_escape: Arc<AtomicBool>,
    command_timeout: Duration,
}

impl ShortcutHandle {
    pub(super) fn start(
        hotkeys: Arc<dyn HotkeySource>,
        worker_commands: Sender<Command>,
        processing: Arc<AtomicBool>,
        cancel_handle: Arc<Mutex<Option<CancelHandle>>>,
        listener: Arc<RuntimeListener>,
        command_timeout: Duration,
        recovery_config: ShortcutRecoveryConfig,
    ) -> Self {
        let (commands, received) = channel();
        let paused = Arc::new(AtomicBool::new(false));
        let overlay_escape = Arc::new(AtomicBool::new(false));
        let supervisor = ShortcutSupervisor::new(
            hotkeys,
            worker_commands,
            commands.clone(),
            processing,
            cancel_handle,
            listener,
            Arc::clone(&paused),
            Arc::clone(&overlay_escape),
            recovery_config,
        );
        thread::Builder::new()
            .name("shortcut-supervisor".to_owned())
            .spawn(move || supervisor.run(received))
            .expect("shortcut supervisor thread could not be spawned");
        Self {
            commands,
            paused,
            overlay_escape,
            command_timeout,
        }
    }

    pub(super) fn set_bindings(&self, bindings: Vec<HotkeyBinding>) {
        let _ = self.commands.send(SupervisorCommand::SetBindings(bindings));
    }

    fn send_ack(&self, build: impl FnOnce(Sender<()>) -> SupervisorCommand) {
        let (ack_tx, ack_rx) = channel();
        if self.commands.send(build(ack_tx)).is_ok() {
            let _ = ack_rx.recv_timeout(self.command_timeout);
        }
    }

    pub(super) fn sync(&self) {
        self.send_ack(SupervisorCommand::Sync);
    }

    pub(super) fn pause(&self) -> AppResult<()> {
        self.request(SupervisorCommand::Pause, "pausing")
    }

    pub(super) fn resume(&self) -> AppResult<()> {
        self.request(SupervisorCommand::Resume, "resuming")
    }

    pub(super) fn start_key_capture(&self, listener: KeyCaptureListener) -> AppResult<()> {
        self.request(
            |reply| SupervisorCommand::StartKeyCapture(listener, reply),
            "starting shortcut recording",
        )
    }

    pub(super) fn stop_key_capture(&self) -> AppResult<()> {
        self.request(
            SupervisorCommand::StopKeyCapture,
            "stopping shortcut recording",
        )
    }

    pub(super) fn stop_key_capture_only(&self) -> AppResult<()> {
        self.request(
            SupervisorCommand::StopKeyCaptureOnly,
            "stopping shortcut recording",
        )
    }

    pub(super) fn watch_escape(&self) {
        self.send_ack(SupervisorCommand::WatchEscape);
    }

    pub(super) fn unwatch_escape(&self) {
        let _ = self.commands.send(SupervisorCommand::UnwatchEscape);
    }

    pub(super) fn set_overlay_escape(&self, wanted: bool) {
        self.overlay_escape.store(wanted, Ordering::SeqCst);
        let _ = self
            .commands
            .send(SupervisorCommand::SetOverlayEscape(wanted));
    }

    pub(super) fn is_overlay_escape_active(&self) -> bool {
        self.overlay_escape.load(Ordering::SeqCst)
    }

    pub(super) fn is_paused(&self) -> bool {
        self.paused.load(Ordering::SeqCst)
    }

    fn request(
        &self,
        build: impl FnOnce(Sender<AppResult<()>>) -> SupervisorCommand,
        action: &str,
    ) -> AppResult<()> {
        let (reply_tx, reply_rx) = channel();
        self.commands
            .send(build(reply_tx))
            .map_err(|_| AppError::internal("shortcut supervisor is no longer running"))?;
        match reply_rx.recv_timeout(self.command_timeout) {
            Ok(result) => result,
            Err(RecvTimeoutError::Timeout) => Err(AppError::timeout(format!(
                "timed out while {action} global shortcuts"
            ))),
            Err(RecvTimeoutError::Disconnected) => Err(AppError::internal(format!(
                "shortcut supervisor stopped while {action} shortcuts"
            ))),
        }
    }
}
