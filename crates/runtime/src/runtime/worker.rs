use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use asr_local::LocalAsrEngine;
use dictation_api::{AsrEngine, Clock};
use dictation_types::{
    AppError, ModeId, ModelDescriptor, ModelId, ShortcutEvent, ShortcutId, Term,
};
use pipeline::{CancelHandle, DictationPipeline, DictationState};

use super::history::{RecordingPolicy, recover_interrupted_recordings};
use super::llm_lifecycle::{ActiveLlm, LlmConnectError, PendingLlm};
use super::preload_failures::PreloadFailures;
use super::selected_audio::SelectedAudio;
use super::shortcuts::ShortcutHandle;
use super::sound::SoundController;
#[cfg(test)]
use super::test_overrides::TestOverrides;
use super::{Command, DictationSetup, RuntimeDeps, RuntimeEvent, RuntimeListener};
use crate::{Press, PressReader};

pub(super) struct LocalSlot {
    pub(super) model: ModelId,
    pub(super) engine: Arc<LocalAsrEngine>,
}

/// A pipeline set up for one or more ordered speech models.
pub(super) struct Current {
    /// Ordered model IDs configured for this pipeline (primary first, then fallbacks).
    pub(super) models: Vec<ModelId>,
    /// Snapshot of dynamic cloud ASR descriptors active in this pipeline so endpoint, region, or
    /// model changes force a rebuild even when model IDs stay unchanged.
    pub(super) cloud_descriptors: Vec<ModelDescriptor>,
    /// Subset of `models` actually built into `engine` (always starts with `models[0]`).
    pub(super) active_models: Vec<ModelId>,
    pub(super) engine: Arc<dyn AsrEngine>,
    pub(super) local_engines: Vec<LocalSlot>,
    pub(super) pipeline: DictationPipeline,
    pub(super) sample_rate_hz: u32,
}

/// Shared snapshot read by the pipeline completion listener without rebuilding the pipeline.
#[derive(Default)]
pub(super) struct LearningState {
    pub(super) enabled: bool,
    pub(super) terms: Vec<Term>,
}

pub(super) struct Worker {
    pub(super) deps: RuntimeDeps,
    pub(super) audio: Arc<SelectedAudio>,
    pub(super) sound: Arc<SoundController>,
    pub(super) listener: Arc<RuntimeListener>,
    pub(super) commands: Sender<Command>,
    pub(super) shortcuts: ShortcutHandle,
    pub(super) processing: Arc<AtomicBool>,
    pub(super) cancel: Arc<Mutex<Option<CancelHandle>>>,
    pub(super) recording_policy: Arc<Mutex<RecordingPolicy>>,
    pub(super) learning_state: Arc<Mutex<LearningState>>,
    pub(super) press_readers: BTreeMap<ShortcutId, PressReader>,
    pub(super) clock: Arc<dyn Clock>,
    pub(super) setup: Option<DictationSetup>,
    pub(super) current: Option<Current>,
    /// Failure from the last primary ASR setup attempt, surfaced when a shortcut tries to start.
    pub(super) primary_setup_error: Option<dictation_types::AppError>,
    /// Last preload failure per local speech model, cleared on load success or model switch.
    pub(super) preload_failures: Arc<Mutex<PreloadFailures>>,
    pub(super) llms: BTreeMap<ModelId, ActiveLlm>,
    /// Local subprocess LLMs currently loading off the worker thread.
    pub(super) pending_llms: BTreeMap<ModelId, PendingLlm>,
    /// Models explicitly unloaded via [`crate::DictationRuntime::unload_llm`] (for example before
    /// deleting files on disk); shortcuts must not reconnect them until settings are reconfigured.
    pub(super) unloaded_llms: BTreeSet<ModelId>,
    pub(super) next_llm_generation: u64,
    /// Last connection failure per configured language model, surfaced on mode start and cleared
    /// when the model connects or is deselected.
    pub(super) llm_errors: BTreeMap<ModelId, LlmConnectError>,
    /// Set when a background LLM finishes while a dictation is active so the pipeline rebuilds
    /// once idle without interrupting recording.
    pub(super) llm_pipeline_dirty: bool,
    /// Shortcut that started the active recording, so other shortcuts cannot stop or cancel it.
    pub(super) active_shortcut: Option<ShortcutId>,
    /// Mode for the active dictation, read by the pipeline completion listener when storing history.
    pub(super) active_mode: Arc<Mutex<Option<ModeId>>>,
    /// Timestamp (ms since Unix epoch) of the most recent history/recording retention sweep.
    pub(super) last_retention_prune_ms: Option<u64>,
    /// Whether leftover crash-recovery `.wav.part` staging files have already been recovered once.
    pub(super) recovered_interrupted: bool,
    /// Monotonic counter paired with the timestamp to avoid staging filename collisions.
    pub(super) staging_seq: u64,
    /// True while an offline history re-transcription is running on a background thread.
    pub(super) retranscribing: Arc<AtomicBool>,
    #[cfg(test)]
    pub(super) overrides: TestOverrides,
}

impl Worker {
    pub(super) fn run(mut self, received: Receiver<Command>) {
        let idle_check = Duration::from_millis(self.deps.config.idle_check_ms);
        loop {
            match received.recv_timeout(idle_check) {
                Ok(Command::Configure(setup)) => self.configure(*setup),
                Ok(Command::ClearPreloadFailure(model_id)) => {
                    self.clear_preload_failure(&model_id);
                }
                Ok(Command::PreloadFinished) => self.unload_if_immediate(),
                Ok(Command::LlmLoaded(outcome)) => self.finish_llm_load(*outcome),
                Ok(Command::UnloadLlm { model_id, reply }) => {
                    self.unload_llm(&model_id);
                    let _ = reply.send(());
                }
                Ok(Command::Shortcut(event)) => self.shortcut(event),
                Ok(Command::TriggerStart {
                    shortcut_id,
                    mode_id,
                }) => {
                    if !self.recording() && !self.processing.load(Ordering::SeqCst) {
                        self.start(shortcut_id, mode_id);
                    }
                }
                Ok(Command::Finish) => self.finish(),
                Ok(Command::CancelRecording) => self.cancel_recording(),
                Ok(Command::Retranscribe {
                    audio,
                    mode_id,
                    reply,
                }) => self.retranscribe(audio, mode_id, reply),
                Err(RecvTimeoutError::Timeout) => {
                    self.unload_if_idle();
                    self.prune_retention(false);
                    self.expire_learning_candidates();
                }
                Err(RecvTimeoutError::Disconnected) => {
                    unreachable!("the worker keeps a sender of its own")
                }
            }
        }
    }

    pub(super) fn emit(&self, event: RuntimeEvent) {
        (self.listener)(&event);
    }

    pub(super) fn recording(&self) -> bool {
        self.current
            .as_ref()
            .is_some_and(|current| current.pipeline.state() == DictationState::Recording)
    }

    fn configure(&mut self, setup: DictationSetup) {
        let models = setup.settings.asr_model_order();
        let next_cloud = setup.cloud_asrs.clone();
        let same_models = match &self.current {
            Some(current) => {
                current.models == models
                    && current.cloud_descriptors == next_cloud
                    && !self.backup_availability_changed(current, &next_cloud)
            }
            None => models.is_empty(),
        };
        let llm_changed = self.configure_llms(&setup);
        if (!same_models || llm_changed) && self.recording() {
            self.cancel_recording();
        }
        let hotkeys = &setup.settings.hotkeys;
        self.press_readers
            .retain(|id, _| hotkeys.iter().any(|binding| &binding.id == id));
        self.shortcuts.sync();
        {
            let mut state = self
                .learning_state
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            state.enabled = setup.learning_enabled;
            state.terms = setup.terms.clone();
        }
        let policy = RecordingPolicy {
            history_enabled: setup.settings.history_enabled,
            retention_days: setup.settings.audio_retention_days,
            audio_format: setup.settings.audio_format,
        };
        *self
            .recording_policy
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = policy;
        if !self.recovered_interrupted {
            self.recovered_interrupted = true;
            if let (Some(history), Some(recordings_dir)) =
                (&self.deps.history, &self.deps.recordings_dir)
                && let Err(error) = recover_interrupted_recordings(
                    &**history,
                    recordings_dir,
                    &*self.clock,
                    policy,
                    &self.deps.audio_config.encoding,
                    &setup.settings.languages,
                )
            {
                log::warn!(
                    target: "runtime",
                    "Could not scan interrupted recordings at startup: {error}"
                );
            }
        }
        self.sound.update_preferences(&setup.settings);
        self.setup = Some(setup);
        self.prune_retention(true);
        if same_models {
            if models.is_empty() {
                self.primary_setup_error = None;
                self.preload_failures
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clear_all();
            } else if self.immediate_unload_enabled() {
                self.unload_if_immediate();
            } else {
                let primary_failed = models.first().is_some_and(|primary| {
                    self.preload_failures
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .contains(primary)
                });
                if primary_failed {
                    self.preload_primary_local_if_unloaded();
                }
            }
            if llm_changed || self.llm_pipeline_dirty {
                self.rebuild_or_mark_pipeline_dirty();
            }
            return;
        }
        self.current = None;
        self.llm_pipeline_dirty = false;
        self.primary_setup_error = None;
        self.preload_failures
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear_all();
        if !models.is_empty() {
            match self.set_up_models(&models, &next_cloud) {
                Ok(current) => self.current = Some(current),
                Err(error) => {
                    log::error!(
                        target: "runtime",
                        "Failed to set up primary speech model (kind={}): {error}",
                        error.kind.code()
                    );
                    self.primary_setup_error = Some(error.clone());
                    self.emit(RuntimeEvent::Failed(error));
                }
            }
        }
    }

    fn clear_active_session(&mut self) {
        self.active_shortcut = None;
        *self
            .active_mode
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
    }

    fn shortcut(&mut self, event: ShortcutEvent) {
        if self.shortcuts.is_paused() {
            return;
        }
        let Some(setup) = &self.setup else {
            return;
        };
        let Some((trigger_mode, mode_id)) = setup
            .settings
            .hotkeys
            .iter()
            .find(|binding| binding.id == event.binding_id)
            .map(|binding| (binding.trigger_mode, binding.mode_id.clone()))
        else {
            return;
        };
        let recording = self.recording();
        if recording && self.active_shortcut.as_ref() != Some(&event.binding_id) {
            return;
        }
        let double_tap_within_ms = self.deps.config.double_tap_within_ms;
        let reader = self
            .press_readers
            .entry(event.binding_id.clone())
            .or_insert_with(|| PressReader::new(double_tap_within_ms));
        match reader.read(trigger_mode, event.state, event.timestamp_ms, recording) {
            Some(Press::Start) => self.start(event.binding_id, mode_id),
            Some(Press::Stop) => self.finish(),
            Some(Press::Cancel) => self.cancel_recording(),
            None => {}
        }
    }

    fn start(&mut self, binding_id: ShortcutId, mode_id: Option<ModeId>) {
        if self.retranscribing.load(Ordering::SeqCst) {
            self.sound.on_pre_start_rejected();
            self.emit(RuntimeEvent::StartFailed(AppError::validation(
                "cannot start dictation while re-transcribing a saved recording",
            )));
            return;
        }
        self.sync_pipeline_llm_if_dirty();
        if self.shortcuts.is_overlay_escape_active() {
            self.emit(RuntimeEvent::DismissRequested);
        }
        if let Some(event) = self.ensure_primary_ready() {
            self.sound.on_pre_start_rejected();
            self.emit(event);
            return;
        }
        if let Some(id) = &mode_id {
            if let Some(event) = self.ensure_mode_ready(id) {
                self.sound.on_pre_start_rejected();
                self.emit(event);
                return;
            }
        } else {
            self.try_reconnect_failed_correction_llm();
        }
        let (source, request) = match self.request(mode_id.as_ref()) {
            Ok(built) => built,
            Err(error) => {
                log::error!(
                    target: "voicedeck::dictation",
                    "Could not prepare dictation request (kind={}): {error}",
                    error.kind.code()
                );
                self.sound.on_pre_start_rejected();
                return self.emit(RuntimeEvent::StartFailed(error));
            }
        };
        self.preload_primary_local_if_unloaded();
        let Some(current) = self.current.as_mut() else {
            return;
        };
        self.audio.select(source);
        let staging_path = if request.keep_audio {
            self.staging_seq = self.staging_seq.wrapping_add(1);
            let seq = self.staging_seq;
            self.deps.recordings_dir.as_ref().map(|dir| {
                dir.join(format!(
                    "{}{}-{seq}{}",
                    audio::STAGING_PREFIX,
                    self.clock.now_ms(),
                    audio::STAGING_SUFFIX
                ))
            })
        } else {
            None
        };
        self.audio.prepare_staging(staging_path);
        self.sound.before_recording_start(source);
        if let Err(error) = current.pipeline.start(request) {
            self.audio.discard_staging();
            log::error!(
                target: "voicedeck::dictation",
                "Could not start dictation capture (kind={}): {error}",
                error.kind.code()
            );
            self.sound.on_start_failed();
            self.unload_if_immediate();
            return self.emit(RuntimeEvent::StartFailed(error));
        }
        self.active_shortcut = Some(binding_id);
        *self
            .active_mode
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = mode_id;
        if let Some(level) = current.pipeline.input_level() {
            self.emit(RuntimeEvent::Listening(level));
        }
        self.shortcuts.watch_escape();
    }

    /// Escape stays watched while the dictation is processed, so it can still be cancelled.
    fn finish(&mut self) {
        if let Some(current) = self.current.as_mut()
            && current.pipeline.state() == DictationState::Recording
        {
            let _ = current.pipeline.finish();
        }
        self.clear_active_session();
        self.shortcuts.unwatch_escape();
        self.sync_pipeline_llm_if_dirty();
        self.unload_if_immediate();
    }

    fn cancel_recording(&mut self) {
        self.shortcuts.unwatch_escape();
        let was_recording = self.recording();
        if let Some(current) = self.current.as_mut()
            && let Err(error) = current.pipeline.cancel_recording()
        {
            self.emit(RuntimeEvent::Failed(error));
        }
        if was_recording {
            self.sound.on_recording_cancelled();
        }
        self.clear_active_session();
        self.sync_pipeline_llm_if_dirty();
        self.unload_if_immediate();
    }
}
