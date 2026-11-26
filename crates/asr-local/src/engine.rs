use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use dictation_api::{AsrEngine, AsrSession, Clock, ModelStore};
use dictation_types::{
    AppError, AppResult, AsrCaps, AsrOptions, CancelToken, ErrorKind, ModelDescriptor, ProviderId,
    RequestRoute, StageTimings, Transcript, TranscriptId, TranscriptSegment,
};

use crate::session::{BufferedSession, StreamingSession};
use crate::{ModelBackend, RecognitionTuning, SpeechModel, capabilities_of};

pub(crate) const STAGE_RECOGNITION: &str = "asr";

pub(crate) const STAGE_MODEL_LOAD: &str = "model_load";

#[derive(Default)]
struct ModelState {
    model: Option<Arc<dyn SpeechModel>>,
    /// Set while one thread loads; the others wait on `load_finished`.
    loading: bool,
    /// Running recognitions; the model is not unloaded while this is non-zero.
    in_use: usize,
    /// A token per unfinished recognition or load, registered when requested, for `interrupt`.
    running: Vec<CancelToken>,
    last_used_ms: u64,
}

/// Dropping it lets the model be unloaded again.
pub(crate) struct InUse {
    engine: Arc<Inner>,
    pub(crate) model: Arc<dyn SpeechModel>,
}

impl Drop for InUse {
    fn drop(&mut self) {
        let now = self.engine.clock.monotonic_ms();
        let mut state = self.engine.state();
        state.in_use = state.in_use.saturating_sub(1);
        state.last_used_ms = now;
    }
}

/// Clears `loading` and wakes waiters even if the load panics.
struct LoadEnds<'a>(&'a Inner);

impl Drop for LoadEnds<'_> {
    fn drop(&mut self) {
        self.0.state().loading = false;
        self.0.load_finished.notify_all();
    }
}

pub(crate) struct Inner {
    backend: Arc<dyn ModelBackend>,
    store: Arc<dyn ModelStore>,
    clock: Arc<dyn Clock>,
    model: ModelDescriptor,
    pub(crate) caps: AsrCaps,
    tuning: RecognitionTuning,
    state: Mutex<ModelState>,
    load_finished: Condvar,
    transcripts: AtomicU64,
}

/// Loads its model on first use and keeps it until [`unload_idle`](Self::unload_idle) or
/// [`unload`](Self::unload).
#[derive(Clone)]
pub struct LocalAsrEngine {
    inner: Arc<Inner>,
}

impl LocalAsrEngine {
    /// The model does not have to be installed yet.
    pub fn new(
        backend: Arc<dyn ModelBackend>,
        store: Arc<dyn ModelStore>,
        clock: Arc<dyn Clock>,
        model: ModelDescriptor,
        tuning: RecognitionTuning,
    ) -> AppResult<Self> {
        tuning.validate()?;
        if model.engine != backend.engine_id() {
            return Err(AppError::validation(format!(
                "model {} is made for the engine '{}', not '{}'",
                model.id,
                model.engine,
                backend.engine_id()
            )));
        }
        let caps = capabilities_of(&model)?;
        backend.check(&model)?;
        Ok(Self {
            inner: Arc::new(Inner {
                backend,
                store,
                clock,
                model,
                caps,
                tuning,
                state: Mutex::new(ModelState::default()),
                load_finished: Condvar::new(),
                transcripts: AtomicU64::new(0),
            }),
        })
    }

    pub fn is_loaded(&self) -> bool {
        self.inner.state().model.is_some()
    }

    pub fn load(&self) -> AppResult<()> {
        let running = self.inner.start_running();
        self.inner.hold_model(&running.token).map(|_| ())
    }

    /// Refused while a recognition or load is running. Returns whether it was loaded.
    pub fn unload(&self) -> AppResult<bool> {
        self.inner.unload_if(|_| true)
    }

    /// Returns whether it was unloaded.
    pub fn unload_idle(&self, idle_timeout_ms: u64) -> AppResult<bool> {
        let now = self.inner.clock.monotonic_ms();
        self.inner.unload_if(|state| {
            state.in_use == 0
                && !state.loading
                && now.saturating_sub(state.last_used_ms) >= idle_timeout_ms
        })
    }
}

/// Dropping it removes its token from the list `interrupt` reaches.
pub(crate) struct Running {
    engine: Arc<Inner>,
    pub(crate) token: CancelToken,
}

impl Drop for Running {
    fn drop(&mut self) {
        let token = &self.token;
        self.engine
            .state()
            .running
            .retain(|other| !other.is_same(token));
    }
}

pub(crate) fn cancelled() -> AppError {
    AppError::cancelled("the recognition was stopped")
}

impl Inner {
    fn state(&self) -> MutexGuard<'_, ModelState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn start_running(self: &Arc<Self>) -> Running {
        let token = CancelToken::new();
        self.state().running.push(token.clone());
        Running {
            engine: Arc::clone(self),
            token,
        }
    }

    pub(crate) fn provider_id(&self) -> ProviderId {
        ProviderId::new(format!("{}/{}", self.model.engine, self.model.id))
    }

    pub(crate) fn route(&self) -> RequestRoute {
        RequestRoute::local(
            STAGE_RECOGNITION,
            self.provider_id(),
            Some(self.model.id.clone()),
        )
    }

    pub(crate) fn next_transcript_id(&self) -> TranscriptId {
        let number = self.transcripts.fetch_add(1, Ordering::Relaxed);
        TranscriptId::new(format!(
            "{}-{}-{number}",
            self.model.id,
            self.clock.now_ms()
        ))
    }

    pub(crate) fn monotonic_ms(&self) -> u64 {
        self.clock.monotonic_ms()
    }

    pub(crate) fn duration_ms(&self, samples: usize) -> u64 {
        let rate = u64::from(self.caps.sample_rate_hz);
        (samples as u64).saturating_mul(1_000) / rate
    }

    pub(crate) fn partial_min_interval_ms(&self) -> u64 {
        self.tuning.partial_min_interval_ms
    }

    /// The model is freed and the store told only after the state lock is released.
    fn unload_if(&self, wanted: impl FnOnce(&ModelState) -> bool) -> AppResult<bool> {
        let taken = {
            let mut state = self.state();
            let busy = state.in_use > 0 || state.loading;
            if !wanted(&state) || (state.model.is_none() && !busy) {
                return Ok(false);
            }
            if busy {
                let err = AppError::already_exists(format!(
                    "model {} is in use and cannot be unloaded now",
                    self.model.id
                ));
                log::warn!(target: "asr_local", "Skipped unloading '{}' ({}): {err}", self.model.id, self.model.engine);
                return Err(err);
            }
            state.model.take()
        };
        drop(taken);
        if let Err(err) = self.store.mark_loaded(&self.model.id, false) {
            log::error!(target: "asr_local", "Unload state update failed for '{}' ({}, kind={}): {err}", self.model.id, self.model.engine, err.kind.code());
            return Err(err);
        }
        log::info!(target: "asr_local", "Unloaded speech model '{}' (engine={})", self.model.id, self.model.engine);
        Ok(true)
    }

    /// Loads (or reloads an unusable model) when needed, waiting if another thread is loading.
    /// Returns the load time when this call loaded it.
    pub(crate) fn hold_model(
        self: &Arc<Self>,
        cancel: &CancelToken,
    ) -> AppResult<(InUse, Option<u64>)> {
        let mut discarded = None;
        let mut state = self.state();
        loop {
            if cancel.is_cancelled() {
                return Err(cancelled());
            }
            if let Some(model) = &state.model {
                if model.is_usable() {
                    let model = Arc::clone(model);
                    state.in_use += 1;
                    return Ok((
                        InUse {
                            engine: Arc::clone(self),
                            model,
                        },
                        None,
                    ));
                }
                discarded = state.model.take();
            }
            if !state.loading {
                break;
            }
            state = self
                .load_finished
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
        state.loading = true;
        drop(state);
        let _ends = LoadEnds(self);
        self.let_go(discarded);

        let started = self.clock.monotonic_ms();
        let loaded = self.load_model(cancel);
        let finished = self.clock.monotonic_ms();
        let load_ms = finished.saturating_sub(started);
        match &loaded {
            Ok(_) => {
                log::info!(target: "asr_local", "Loaded speech model '{}' (engine={}, load_ms={load_ms})", self.model.id, self.model.engine)
            }
            Err(err) if err.is_cancelled() => {
                log::info!(target: "asr_local", "Cancelled loading speech model '{}' (engine={}, elapsed_ms={load_ms})", self.model.id, self.model.engine)
            }
            Err(err) => {
                log::error!(target: "asr_local", "Failed to load speech model '{}' (engine={}, kind={}, elapsed_ms={load_ms}): {err}", self.model.id, self.model.engine, err.kind.code())
            }
        }

        let mut state = self.state();
        loaded.map(|model| {
            state.model = Some(Arc::clone(&model));
            state.in_use += 1;
            state.last_used_ms = finished;
            (
                InUse {
                    engine: Arc::clone(self),
                    model,
                },
                Some(load_ms),
            )
        })
    }

    pub(crate) fn discard_if_unusable(&self, model: &Arc<dyn SpeechModel>) {
        if model.is_usable() {
            return;
        }
        let taken = {
            let mut state = self.state();
            match &state.model {
                Some(current) if Arc::ptr_eq(current, model) => state.model.take(),
                _ => None,
            }
        };
        self.let_go(taken);
    }

    fn let_go(&self, taken: Option<Arc<dyn SpeechModel>>) {
        if taken.is_some() {
            drop(taken);
            self.store.mark_loaded(&self.model.id, false).ok();
        }
    }

    fn load_model(&self, cancel: &CancelToken) -> AppResult<Arc<dyn SpeechModel>> {
        let dir = if self.model.provided_by_system {
            PathBuf::new()
        } else {
            self.store.local_path(&self.model.id)?.ok_or_else(|| {
                AppError::model(format!("model {} is not installed", self.model.id))
            })?
        };
        let model: Arc<dyn SpeechModel> =
            Arc::from(self.backend.load(&self.model, &dir, &self.tuning, cancel)?);
        self.store.mark_loaded(&self.model.id, true)?;
        Ok(model)
    }

    pub(crate) fn check(&self, opts: &AsrOptions, duration_secs: Option<u32>) -> AppResult<()> {
        if let Some(wanted) = &opts.model_id
            && wanted != &self.model.id
        {
            return Err(AppError::validation(format!(
                "this engine recognises with model {}, not {wanted}",
                self.model.id
            )));
        }
        let violations = self.caps.check_options(opts, duration_secs);
        if violations.is_empty() {
            Ok(())
        } else {
            Err(AppError::unsupported(format!(
                "model {} cannot do what was asked: {violations:?}",
                self.model.id
            )))
        }
    }

    pub(crate) fn check_length(&self, samples: usize) -> AppResult<()> {
        let rate = self.caps.sample_rate_hz as usize;
        match self.caps.max_duration_secs {
            Some(max_secs) if samples > (max_secs as usize).saturating_mul(rate) => {
                Err(AppError::validation(format!(
                    "this piece of audio is longer than the {max_secs} s model {} takes at once; \
                     cut longer recordings into pieces",
                    self.model.id
                )))
            }
            _ => Ok(()),
        }
    }

    /// `samples` are mono at the model's sample rate.
    pub(crate) fn recognise(
        self: &Arc<Self>,
        samples: &[f32],
        opts: &AsrOptions,
    ) -> AppResult<Transcript> {
        let duration_ms = self.duration_ms(samples.len());
        self.check(opts, None)?;
        self.check_length(samples.len())?;

        let mut timings = StageTimings::default();
        let id = self.next_transcript_id();
        let piece_texts = if samples.is_empty() {
            Vec::new()
        } else {
            let running = self.start_running();
            let mut tried = false;
            loop {
                let (held, load_ms) = self.hold_model(&running.token)?;
                if let Some(load_ms) = load_ms {
                    timings.record(STAGE_MODEL_LOAD, load_ms);
                }
                let started = self.clock.monotonic_ms();
                let outcome = held.model.recognise_segments(
                    samples,
                    self.caps.sample_rate_hz,
                    opts,
                    &running.token,
                );
                let model = Arc::clone(&held.model);
                drop(held);
                self.discard_if_unusable(&model);
                if let Err(ref err) = outcome
                    && err.kind != ErrorKind::Timeout
                    && !tried
                    && !model.is_usable()
                    && model.stopped_by_cancel()
                    && !running.token.is_cancelled()
                {
                    tried = true;
                    continue;
                }
                let pieces = outcome?;
                timings.record(
                    STAGE_RECOGNITION,
                    self.clock.monotonic_ms().saturating_sub(started),
                );
                break pieces;
            }
        };

        let mut segments = Vec::with_capacity(piece_texts.len());
        for piece in piece_texts {
            let trimmed = piece.trim();
            if !trimmed.is_empty() {
                segments.push(TranscriptSegment::new(trimmed.to_owned(), 0, duration_ms)?);
            }
        }
        let raw_text = segments
            .iter()
            .map(|seg| seg.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");

        let mut transcript = Transcript::new(id, raw_text, opts.languages.clone());
        transcript.segments = segments;
        transcript.audio_duration_ms = duration_ms;
        transcript.timings = timings;
        transcript.add_route(self.route());
        Ok(transcript)
    }
}

impl AsrEngine for LocalAsrEngine {
    fn id(&self) -> ProviderId {
        self.inner.provider_id()
    }

    fn capabilities(&self) -> AsrCaps {
        self.inner.caps.clone()
    }

    /// Cancels unfinished work only; work requested afterwards is not affected.
    fn interrupt(&self) {
        let running = std::mem::take(&mut self.inner.state().running);
        for token in running {
            token.cancel();
        }
    }

    fn start(&self, opts: AsrOptions) -> AppResult<Box<dyn AsrSession>> {
        self.inner.check(&opts, None)?;
        if opts.streaming {
            Ok(Box::new(StreamingSession::open(
                Arc::clone(&self.inner),
                opts,
            )?))
        } else {
            Ok(Box::new(BufferedSession::new(
                Arc::clone(&self.inner),
                opts,
            )))
        }
    }
}
