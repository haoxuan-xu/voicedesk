use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

#[cfg(test)]
mod ask_mode_tests;
mod audio_retention;
#[cfg(test)]
mod audio_source_tests;
#[cfg(test)]
mod capability_tests;
#[cfg(test)]
mod cloud_and_fallback_tests;
#[cfg(test)]
mod escape_cancel_tests;
mod history;
#[cfg(test)]
mod history_tests;
#[cfg(test)]
mod history_trace_tests;
mod idle_unload;
#[cfg(test)]
mod idle_unload_tests;
#[cfg(test)]
mod learning_tests;
mod llm_lifecycle;
mod llm_router;
mod llm_setup;
#[cfg(test)]
mod llm_tests;
#[cfg(test)]
mod mode_shortcut_supervisor_tests;
#[cfg(test)]
mod mode_tests;
mod model_setup;
#[cfg(test)]
mod model_setup_tests;
mod pipeline_wiring;
#[cfg(test)]
mod preload_failure_tests;
mod preload_failures;
#[cfg(test)]
mod recording_tests;
mod request;
mod retranscribe;
#[cfg(test)]
mod retranscribe_tests;
mod selected_audio;
#[cfg(test)]
mod shortcut_conflict_tests;
#[cfg(test)]
mod shortcut_pause_tests;
#[cfg(test)]
mod shortcut_recovery_tests;
mod shortcuts;
mod sound;
#[cfg(test)]
mod sound_tests;
#[cfg(test)]
mod test_overrides;
mod trace;
#[cfg(test)]
mod tray_trigger_tests;
mod types;
mod worker;

use dictation_api::{Clock, KeyCaptureListener};
use dictation_types::{
    AppError, AppResult, AudioChunk, ModeId, ModelId, ShortcutEvent, ShortcutId,
};
use pipeline::CancelHandle;

pub use self::audio_retention::{audio_retention_cutoff_ms, history_retention_cutoff_ms};
use self::history::RecordingPolicy;
use self::llm_lifecycle::LlmLoadedOutcome;
use self::preload_failures::PreloadFailures;
pub use self::retranscribe::RetranscribeResult;
use self::selected_audio::SelectedAudio;
use self::shortcuts::ShortcutHandle;
use self::sound::SoundController;
#[cfg(test)]
pub(crate) use self::test_overrides::{CloudEngineFactory, LlmResolver, TestOverrides};
pub use self::types::{
    DictationSetup, ModeNotReadyReason, ModeSetup, RuntimeDeps, RuntimeEvent, RuntimeListener,
};
use self::worker::{Current, LearningState, LocalSlot, Worker};
use crate::clock::{MS_PER_SECOND, SECONDS_PER_DAY, SystemClock};

/// Watched only while recording, so the key works as usual otherwise.
const CANCEL_SHORTCUT: &str = "cancel-dictation";

enum Command {
    Configure(Box<DictationSetup>),
    ClearPreloadFailure(ModelId),
    PreloadFinished,
    LlmLoaded(Box<LlmLoadedOutcome>),
    UnloadLlm {
        model_id: ModelId,
        reply: Sender<()>,
    },
    Shortcut(ShortcutEvent),
    TriggerStart {
        shortcut_id: ShortcutId,
        mode_id: Option<ModeId>,
    },
    /// The recording ended by itself.
    Finish,
    CancelRecording,
    Retranscribe {
        audio: AudioChunk,
        mode_id: Option<ModeId>,
        reply: Sender<AppResult<RetranscribeResult>>,
    },
}

/// Runs dictations on a thread of its own, driven by the shortcuts and the user's settings.
pub struct DictationRuntime {
    commands: Sender<Command>,
    shortcuts: ShortcutHandle,
    processing: Arc<AtomicBool>,
    cancel: Arc<Mutex<Option<CancelHandle>>>,
}

impl DictationRuntime {
    pub fn start(deps: RuntimeDeps, listener: Arc<RuntimeListener>) -> Self {
        Self::start_worker(
            deps,
            #[cfg(test)]
            TestOverrides::default(),
            listener,
        )
    }

    #[cfg(test)]
    pub(crate) fn start_with_specs(
        deps: RuntimeDeps,
        specs: Vec<Arc<dyn asr_local::BackendSpec>>,
        listener: Arc<RuntimeListener>,
    ) -> Self {
        Self::start_worker(
            deps,
            TestOverrides {
                specs: Some(specs),
                ..TestOverrides::default()
            },
            listener,
        )
    }

    #[cfg(test)]
    pub(crate) fn start_with_overrides(
        deps: RuntimeDeps,
        overrides: TestOverrides,
        listener: Arc<RuntimeListener>,
    ) -> Self {
        Self::start_worker(deps, overrides, listener)
    }

    fn start_worker(
        deps: RuntimeDeps,
        #[cfg(test)] overrides: TestOverrides,
        listener: Arc<RuntimeListener>,
    ) -> Self {
        let (commands, received) = channel();
        let processing = Arc::new(AtomicBool::new(false));
        let cancel = Arc::new(Mutex::new(None));
        let audio = Arc::new(SelectedAudio::new(
            Arc::clone(&deps.audio),
            deps.system_audio.clone(),
        ));
        let sound = Arc::new(SoundController::new(
            deps.audio_muter.clone(),
            deps.sound_cues.clone(),
        ));
        #[cfg(test)]
        let clock: Arc<dyn Clock> = overrides
            .clock
            .clone()
            .unwrap_or_else(|| Arc::new(SystemClock::new()));
        #[cfg(not(test))]
        let clock: Arc<dyn Clock> = Arc::new(SystemClock::new());
        let shortcuts = ShortcutHandle::start(
            Arc::clone(&deps.hotkeys),
            commands.clone(),
            Arc::clone(&processing),
            Arc::clone(&cancel),
            Arc::clone(&listener),
            Duration::from_millis(deps.config.shortcut_command_timeout_ms),
            deps.config.shortcut_recovery.clone(),
        );
        let worker = Worker {
            press_readers: BTreeMap::new(),
            clock,
            deps,
            audio,
            sound,
            listener,
            commands: commands.clone(),
            shortcuts: shortcuts.clone(),
            processing: Arc::clone(&processing),
            cancel: Arc::clone(&cancel),
            recording_policy: Arc::new(Mutex::new(RecordingPolicy::default())),
            learning_state: Arc::new(Mutex::new(LearningState::default())),
            setup: None,
            current: None,
            primary_setup_error: None,
            preload_failures: Arc::new(Mutex::new(PreloadFailures::default())),
            llms: BTreeMap::new(),
            pending_llms: BTreeMap::new(),
            unloaded_llms: BTreeSet::new(),
            next_llm_generation: 0,
            llm_errors: BTreeMap::new(),
            llm_pipeline_dirty: false,
            active_shortcut: None,
            active_mode: Arc::new(Mutex::new(None)),
            last_retention_prune_ms: None,
            recovered_interrupted: false,
            staging_seq: 0,
            retranscribing: Arc::new(AtomicBool::new(false)),
            #[cfg(test)]
            overrides,
        };
        thread::spawn(move || worker.run(received));
        Self {
            commands,
            shortcuts,
            processing,
            cancel,
        }
    }

    /// Applies the settings: shortcuts are registered again and a changed model is loaded.
    pub fn configure(&self, setup: DictationSetup) {
        self.shortcuts.set_bindings(setup.settings.hotkeys.clone());
        let _ = self.commands.send(Command::Configure(Box::new(setup)));
    }

    /// Starts recording directly from UI controls (such as the tray menu), bypassing global
    /// shortcut pause state while reusing model and mode readiness checks.
    pub fn trigger_start(&self, shortcut_id: ShortcutId, mode_id: Option<ModeId>) {
        let _ = self.commands.send(Command::TriggerStart {
            shortcut_id,
            mode_id,
        });
    }

    /// Finishes an active recording and proceeds with recognition.
    pub fn trigger_stop(&self) {
        let _ = self.commands.send(Command::Finish);
    }

    /// Re-transcribes a previously saved audio recording through the currently configured speech
    /// engine, text cleaner, and optional correction/mode language model.
    pub fn retranscribe_audio(
        &self,
        audio: AudioChunk,
        mode_id: Option<ModeId>,
    ) -> AppResult<RetranscribeResult> {
        let (reply_tx, reply_rx) = channel();
        self.commands
            .send(Command::Retranscribe {
                audio,
                mode_id,
                reply: reply_tx,
            })
            .map_err(|_| AppError::internal("dictation runtime is not running"))?;
        reply_rx
            .recv()
            .map_err(|_| AppError::internal("re-transcription stopped unexpectedly"))?
    }

    /// Clears any recorded preload failure for `model_id` (for example after reinstalling or
    /// importing its files) and retries preloading immediately when it is the active primary.
    pub fn clear_preload_failure(&self, model_id: &ModelId) {
        let _ = self
            .commands
            .send(Command::ClearPreloadFailure(model_id.clone()));
    }

    /// Cancels the dictation under way, recording or being processed; nothing is inserted.
    pub fn cancel(&self) {
        cancel(&self.processing, &self.cancel, &self.commands);
    }

    /// Temporarily stops watching global shortcuts (for example while recording a new shortcut
    /// binding) until [`Self::resume_shortcuts`] is called.
    pub fn pause_shortcuts(&self) -> AppResult<()> {
        self.shortcuts.pause()
    }

    /// Resumes watching global shortcuts after [`Self::pause_shortcuts`].
    pub fn resume_shortcuts(&self) -> AppResult<()> {
        self.shortcuts.resume()
    }

    /// Pauses global shortcuts and begins raw keyboard capture for shortcut recording.
    pub fn start_key_capture(&self, listener: KeyCaptureListener) -> AppResult<()> {
        self.shortcuts.start_key_capture(listener)
    }

    /// Stops raw keyboard capture and resumes global shortcuts with the latest bindings.
    pub fn stop_key_capture(&self) -> AppResult<()> {
        self.shortcuts.stop_key_capture()
    }

    /// Stops raw keyboard capture without resuming global shortcuts, used when global shortcuts
    /// were explicitly paused by the user before recording started.
    pub fn stop_key_capture_only(&self) -> AppResult<()> {
        self.shortcuts.stop_key_capture_only()
    }

    /// Registers or unregisters global `Escape` for dismissing a visible floating result overlay,
    /// sharing the escape watch with in-flight recording/processing cancellation.
    pub fn set_dismiss_escape(&self, active: bool) {
        self.shortcuts.set_overlay_escape(active);
    }

    /// Stops and disconnects any active local helper for `model_id`, waiting until its process
    /// has shut down so model files on disk can be safely removed.
    pub fn unload_llm(&self, model_id: &ModelId) {
        let (tx, rx) = channel();
        if self
            .commands
            .send(Command::UnloadLlm {
                model_id: model_id.clone(),
                reply: tx,
            })
            .is_ok()
        {
            let _ = rx.recv();
        }
    }
}

fn cancel(
    processing: &AtomicBool,
    handle: &Mutex<Option<CancelHandle>>,
    commands: &Sender<Command>,
) {
    if processing.load(Ordering::SeqCst) {
        if let Some(handle) = handle
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
        {
            handle.cancel();
        }
    } else {
        let _ = commands.send(Command::CancelRecording);
    }
}
