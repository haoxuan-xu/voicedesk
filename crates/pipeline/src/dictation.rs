use std::sync::Arc;
use std::time::Duration;

use dictation_api::{AsrEngine, AudioSource, Clock, LlmEngine, TextInjector};
use dictation_types::{
    AppError, AppResult, AudioChunk, ErrorKind, InputLevel, OutputTiming, Transcript, TranscriptId,
};

#[path = "dictation_process.rs"]
mod process;

use crate::continuation::ContinuationState;
use crate::incremental_llm::{IncrementalKind, IncrementalLlm};
use crate::recognizer::{Inserting, Recognizer};
use crate::recorder::{Cutting, Recorder};
use crate::text_chunks::is_chunkable_mode;
use crate::{
    CancelHandle, DictationOutcome, DictationRequest, DictationState, PipelineEvent,
    PipelineListener, SpeechSplitter,
};

const MS_PER_SECOND: u64 = 1_000;

pub(super) struct FailedContext {
    pub text: Option<String>,
    pub transcript: Option<Transcript>,
    pub recorded_audio: Option<Arc<AudioChunk>>,
}

pub struct PipelineDeps {
    pub audio: Arc<dyn AudioSource>,
    pub splitter: Arc<dyn SpeechSplitter>,
    pub engine: Arc<dyn AsrEngine>,
    pub injector: Arc<dyn TextInjector>,
    pub llm: Option<Arc<dyn LlmEngine>>,
}

struct Active {
    id: TranscriptId,
    request: DictationRequest,
    preceding_char: Option<char>,
    recorder: Recorder,
    /// Shared with the recording, which hands it each stretch of speech.
    recognizer: Arc<Recognizer>,
    /// Optional background per-segment LLM processor running in parallel with recording.
    incremental_llm: Option<IncrementalLlm>,
}

/// Frames of `ms` milliseconds at `rate`.
fn frames(ms: u32, rate: u32) -> usize {
    (u64::from(ms) * u64::from(rate) / MS_PER_SECOND) as usize
}

/// Runs dictations one at a time on the caller's thread; [`Self::cancel_handle`] cancels the
/// one being processed from another.
pub struct DictationPipeline {
    deps: PipelineDeps,
    state: DictationState,
    active: Option<Active>,
    cancel: CancelHandle,
    listener: Option<Arc<PipelineListener>>,
    started: u64,
    continuation: ContinuationState,
}

impl DictationPipeline {
    pub fn new(deps: PipelineDeps) -> Self {
        let cancel = CancelHandle::new(Arc::clone(&deps.engine));
        Self {
            deps,
            state: DictationState::Idle,
            active: None,
            cancel,
            listener: None,
            started: 0,
            continuation: ContinuationState::new(),
        }
    }

    /// Uses `clock` for monotonic timing such as the cross-utterance spacing window.
    pub fn with_clock(mut self, clock: Arc<dyn Clock>) -> Self {
        self.continuation.set_clock(clock);
        self
    }

    pub fn set_listener(&mut self, listener: Arc<PipelineListener>) {
        self.listener = Some(listener);
    }

    pub fn cancel_handle(&self) -> CancelHandle {
        self.cancel.clone()
    }

    pub fn state(&self) -> DictationState {
        self.state
    }

    /// How loud the input is, while recording.
    pub fn input_level(&self) -> Option<InputLevel> {
        self.active.as_ref().map(|active| active.recorder.level())
    }

    /// Starts recording. Fails while another dictation is under way.
    pub fn start(&mut self, request: DictationRequest) -> AppResult<TranscriptId> {
        if self.state != DictationState::Idle {
            return Err(AppError::validation("a dictation is already under way"));
        }
        request.partial.validate()?;
        if let Some(correction) = &request.correction {
            correction.validate()?;
        }
        if let Some(mode) = &request.mode {
            mode.validate()?;
        }
        let preceding_char = self.continuation.preceding_char(&request);
        let session = self.deps.audio.start_capture(request.capture.clone())?;
        self.started += 1;
        let id = TranscriptId::new(format!("dictation-{}", self.started));
        self.cancel.reset();
        self.move_to(&id, DictationState::Recording);
        let incremental_kind = if request.output == OutputTiming::AtTheEnd
            && !self.deps.engine.capabilities().supports_streaming
        {
            if let Some(mode_req) = &request.mode {
                is_chunkable_mode(mode_req)
                    .then(|| IncrementalKind::Translation(Box::new(mode_req.clone())))
            } else {
                request
                    .correction
                    .as_ref()
                    .map(|corr| IncrementalKind::Correction(corr.clone()))
            }
        } else {
            None
        };
        let (incremental_llm, incremental_sender) = match (incremental_kind, &self.deps.llm) {
            (Some(kind), Some(llm)) => {
                let (worker, sender) = IncrementalLlm::start(
                    id.clone(),
                    Arc::clone(llm),
                    kind,
                    request.recognition.clone(),
                    request.terms.clone(),
                    self.cancel.token(),
                    self.listener.clone(),
                );
                (Some(worker), Some(sender))
            }
            _ => (None, None),
        };
        let recognizer = Arc::new(Recognizer::start(
            id.clone(),
            Arc::clone(&self.deps.engine),
            Arc::clone(&self.deps.splitter),
            self.inserting(&request),
            self.cancel.clone(),
            self.listener.clone(),
            preceding_char,
            incremental_sender,
            &request,
        ));
        let rate = request.capture.sample_rate_hz;
        let cutting = Cutting {
            splitter: Arc::clone(&self.deps.splitter),
            check_every: frames(request.pause_check_ms, rate),
            sample_rate_hz: rate,
            stream_audio: self.deps.engine.capabilities().supports_streaming,
            speculative_ahead: request.output == OutputTiming::Live,
            ahead_interval: Duration::from_millis(request.partial.ahead_interval_ms),
        };
        let wait = Duration::from_millis(u64::from(request.capture.frame_duration_ms));
        let listener = self.listener.clone();
        let ended_id = id.clone();
        let no_signal_listener = self.listener.clone();
        let no_signal_id = id.clone();
        let recorder = Recorder::start(
            session,
            wait,
            cutting,
            request.keep_audio,
            Arc::clone(&recognizer),
            move |reason| {
                if let Some(listener) = listener {
                    listener(&PipelineEvent::RecordingEnded {
                        id: ended_id,
                        reason,
                    });
                }
            },
            move |active| {
                if let Some(listener) = &no_signal_listener {
                    listener(&PipelineEvent::MicrophoneNoSignal {
                        id: no_signal_id.clone(),
                        active,
                    });
                }
            },
        );
        self.active = Some(Active {
            id: id.clone(),
            request,
            preceding_char,
            recorder,
            recognizer,
            incremental_llm,
        });
        Ok(id)
    }

    fn inserting(&self, request: &DictationRequest) -> Inserting {
        Inserting {
            injector: Arc::clone(&self.deps.injector),
            method: request.insert_method,
        }
    }

    /// Drops the recording under way; nothing more is inserted.
    pub fn cancel_recording(&mut self) -> AppResult<()> {
        let Some(active) = self.active.take() else {
            return Ok(());
        };
        self.cancel.cancel();
        let stopped = active.recorder.cancel();
        if let Ok(recognizer) = Arc::try_unwrap(active.recognizer) {
            let _ = recognizer.finish();
            if let Some(incremental) = active.incremental_llm {
                let _ = incremental.finish();
            }
        }
        self.move_to(&active.id, DictationState::Idle);
        self.emit(PipelineEvent::Cancelled { id: active.id });
        stopped
    }

    /// Stops recording, then recognises what is left, cleans up and inserts what was said. A
    /// cancel while this runs ends it with a cancelled error and inserts nothing more.
    pub fn finish(&mut self) -> AppResult<DictationOutcome> {
        let Some(active) = self.active.take() else {
            return Err(AppError::validation("no dictation is being recorded"));
        };
        let id = active.id.clone();
        let mode_id = active
            .request
            .mode
            .as_ref()
            .map(|mode| mode.mode.id.clone());
        let stopped = active.recorder.stop();
        self.move_to(&id, DictationState::Processing);
        let mut failed_ctx = FailedContext {
            text: None,
            transcript: None,
            recorded_audio: None,
        };
        let result = self.process(
            active.id,
            active.request,
            active.preceding_char,
            active.recognizer,
            active.incremental_llm,
            stopped,
            &mut failed_ctx,
        );
        if let Ok(outcome) = &result {
            self.continuation.record_outcome(outcome);
        }
        self.move_to(&id, DictationState::Idle);
        match &result {
            Ok(outcome) => self.emit(PipelineEvent::Completed {
                outcome: Box::new(outcome.clone()),
            }),
            Err(error) if error.kind == ErrorKind::Cancelled => {
                self.emit(PipelineEvent::Cancelled { id });
            }
            Err(error) => {
                self.emit(PipelineEvent::Failed {
                    id,
                    error: error.clone(),
                    mode_id,
                    text: failed_ctx.text,
                    transcript: failed_ctx.transcript.map(Box::new),
                    recorded_audio: failed_ctx.recorded_audio,
                });
            }
        }
        result
    }

    fn check_cancelled(&self) -> AppResult<()> {
        if self.cancel.is_cancelled() {
            Err(AppError::cancelled("the dictation was cancelled"))
        } else {
            Ok(())
        }
    }

    fn move_to(&mut self, id: &TranscriptId, to: DictationState) {
        let from = std::mem::replace(&mut self.state, to);
        self.emit(PipelineEvent::StateChanged {
            id: id.clone(),
            from,
            to,
        });
    }

    fn emit(&self, event: PipelineEvent) {
        if let Some(listener) = &self.listener {
            listener(&event);
        }
    }
}
