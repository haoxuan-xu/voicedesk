//! Single-worker incremental LLM processor that runs per-segment correction or non-display
//! translation in parallel while a batch speech recogniser commits pause-cut pieces during
//! recording.

use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use dictation_api::LlmEngine;
use dictation_types::{
    AppError, AppResult, AsrOptions, CancelToken, ModeId, OutputTiming, Term, TokenUsage,
    TranscriptId, TranscriptSegment,
};

use crate::correction;
use crate::mode;
use crate::text_chunks::{
    accumulate_usage, correction_with_min_chars, join_text_pieces, mode_without_min_chars,
    split_for_llm,
};
use crate::trace::elapsed_ms;
use crate::{CorrectionRequest, ModeRequest, PipelineEvent, PipelineListener};

#[derive(Clone)]
pub(crate) enum IncrementalKind {
    Correction(CorrectionRequest),
    Translation(Box<ModeRequest>),
}

impl IncrementalKind {
    fn event_mode(&self) -> Option<ModeId> {
        match self {
            Self::Correction(_) => None,
            Self::Translation(req) => Some(req.mode.id.clone()),
        }
    }
}

struct PieceJob {
    raw_segments: Vec<TranscriptSegment>,
    cleaned_text: String,
}

#[derive(Default)]
struct NoticeState {
    processing_phase: bool,
    active_llm_call: bool,
    emitted: bool,
}

struct NoticeGate {
    id: TranscriptId,
    mode: Option<ModeId>,
    listener: Option<Arc<PipelineListener>>,
    state: Mutex<NoticeState>,
}

impl NoticeGate {
    fn new(
        id: TranscriptId,
        mode: Option<ModeId>,
        listener: Option<Arc<PipelineListener>>,
    ) -> Self {
        Self {
            id,
            mode,
            listener,
            state: Mutex::new(NoticeState::default()),
        }
    }

    fn on_llm_start(&self) {
        let should_emit = {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            guard.active_llm_call = true;
            if guard.processing_phase && !guard.emitted {
                guard.emitted = true;
                true
            } else {
                false
            }
        };
        if should_emit {
            self.emit();
        }
    }

    fn on_llm_end(&self) {
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        guard.active_llm_call = false;
    }

    fn enter_processing(&self) {
        let should_emit = {
            let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            guard.processing_phase = true;
            if guard.active_llm_call && !guard.emitted {
                guard.emitted = true;
                true
            } else {
                false
            }
        };
        if should_emit {
            self.emit();
        }
    }

    fn emit(&self) {
        if let Some(listener) = &self.listener {
            listener(&PipelineEvent::LlmProcessing {
                id: self.id.clone(),
                mode: self.mode.clone(),
            });
        }
    }
}

#[derive(Clone)]
pub(crate) struct IncrementalLlmSender {
    jobs: Sender<PieceJob>,
}

impl IncrementalLlmSender {
    pub(crate) fn push(&self, raw_segments: Vec<TranscriptSegment>, cleaned_text: String) {
        if cleaned_text.trim().is_empty() {
            return;
        }
        let _ = self.jobs.send(PieceJob {
            raw_segments,
            cleaned_text,
        });
    }
}

pub(crate) struct IncrementalOutcome {
    pub text: String,
    pub corrected: bool,
    pub mode_applied: bool,
    pub token_usage: Option<TokenUsage>,
    pub llm_ms: Option<u64>,
    pub failure: Option<AppError>,
}

/// Runs incremental per-segment correction or translation on a single serial worker thread while
/// recording is still active.
pub(crate) struct IncrementalLlm {
    jobs: Option<Sender<PieceJob>>,
    notice: Arc<NoticeGate>,
    thread: JoinHandle<IncrementalOutcome>,
}

impl IncrementalLlm {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn start(
        id: TranscriptId,
        llm: Arc<dyn LlmEngine>,
        kind: IncrementalKind,
        recognition: AsrOptions,
        terms: Vec<Term>,
        cancel: CancelToken,
        listener: Option<Arc<PipelineListener>>,
    ) -> (Self, IncrementalLlmSender) {
        let (tx, rx) = channel::<PieceJob>();
        let notice = Arc::new(NoticeGate::new(id, kind.event_mode(), listener));
        let worker_notice = Arc::clone(&notice);
        let thread = thread::spawn(move || {
            let mut worker = IncrementalWorker {
                llm,
                kind,
                recognition,
                terms,
                cancel,
                notice: worker_notice,
                pending_text: String::new(),
                pending_segments: Vec::new(),
                outputs: Vec::new(),
                processed_chunks: 0,
                any_corrected: false,
                any_mode_applied: false,
                ran_llm: false,
                token_usage: None,
                llm_ms: 0,
                failure: None,
            };
            while let Ok(job) = rx.recv() {
                if worker.cancel.is_cancelled() || worker.failure.is_some() {
                    continue;
                }
                worker.accept(job);
            }
            if !worker.cancel.is_cancelled() && worker.failure.is_none() {
                worker.flush_pending();
            }
            worker.into_outcome()
        });
        let sender = IncrementalLlmSender { jobs: tx.clone() };
        (
            Self {
                jobs: Some(tx),
                notice,
                thread,
            },
            sender,
        )
    }

    pub(crate) fn enter_processing(&self) {
        self.notice.enter_processing();
    }

    pub(crate) fn finish(mut self) -> AppResult<IncrementalOutcome> {
        self.jobs.take();
        self.thread
            .join()
            .map_err(|_| AppError::internal("language-model post-processing stopped unexpectedly"))
    }
}

struct IncrementalWorker {
    llm: Arc<dyn LlmEngine>,
    kind: IncrementalKind,
    recognition: AsrOptions,
    terms: Vec<Term>,
    cancel: CancelToken,
    notice: Arc<NoticeGate>,
    pending_text: String,
    pending_segments: Vec<TranscriptSegment>,
    outputs: Vec<String>,
    processed_chunks: usize,
    any_corrected: bool,
    any_mode_applied: bool,
    ran_llm: bool,
    token_usage: Option<TokenUsage>,
    llm_ms: u64,
    failure: Option<AppError>,
}

impl IncrementalWorker {
    fn accept(&mut self, job: PieceJob) {
        if self.pending_text.is_empty() {
            self.pending_text = job.cleaned_text;
        } else {
            self.pending_text = join_text_pieces(&[self.pending_text.clone(), job.cleaned_text]);
        }
        self.pending_segments.extend(job.raw_segments);

        let ready = self.processed_chunks > 0
            || match &self.kind {
                IncrementalKind::Correction(req) => {
                    self.pending_text.chars().count() >= req.tuning.skip_under_chars
                }
                IncrementalKind::Translation(req) => {
                    req.mode.should_run_llm(self.pending_text.chars().count())
                }
            };
        if ready {
            self.process_pending();
        }
    }

    fn flush_pending(&mut self) {
        if !self.pending_text.is_empty() {
            self.process_pending();
        }
    }

    fn process_pending(&mut self) {
        let text = std::mem::take(&mut self.pending_text);
        let segments = std::mem::take(&mut self.pending_segments);
        if text.trim().is_empty() {
            return;
        }
        let had_prior = self.processed_chunks > 0;
        match self.kind.clone() {
            IncrementalKind::Correction(req) => {
                if !had_prior && text.chars().count() < req.tuning.skip_under_chars {
                    self.outputs.push(text);
                    return;
                }
                let chunk_req = correction_with_min_chars(&req, 0);
                for chunk in split_for_llm(&text, req.tuning.max_chunk_chars) {
                    if self.cancel.is_cancelled() {
                        break;
                    }
                    let started = Instant::now();
                    let notice = Arc::clone(&self.notice);
                    let mut started_call = false;
                    let result = correction::correct(
                        &self.llm,
                        &chunk,
                        &chunk_req,
                        &self.terms,
                        &self.cancel,
                        || {
                            started_call = true;
                            notice.on_llm_start();
                        },
                    );
                    if started_call {
                        self.notice.on_llm_end();
                        self.ran_llm = true;
                        self.processed_chunks += 1;
                        self.llm_ms = self.llm_ms.saturating_add(elapsed_ms(started));
                    }
                    accumulate_usage(&mut self.token_usage, result.token_usage);
                    let piece = if result.corrected {
                        self.any_corrected = true;
                        text::restore_terms(&result.text, &self.terms)
                    } else {
                        result.text
                    };
                    self.outputs.push(piece);
                }
            }
            IncrementalKind::Translation(req) => {
                if !had_prior && !req.mode.should_run_llm(text.chars().count()) {
                    self.outputs.push(text);
                    return;
                }
                let chunk_req = mode_without_min_chars(&req);
                for chunk in split_for_llm(&text, req.tuning.max_chunk_chars) {
                    if self.cancel.is_cancelled() {
                        break;
                    }
                    let started = Instant::now();
                    let notice = Arc::clone(&self.notice);
                    let mut started_call = false;
                    let res = mode::run(
                        Some(&self.llm),
                        &chunk,
                        &segments,
                        &chunk_req,
                        &self.recognition,
                        &self.terms,
                        OutputTiming::AtTheEnd,
                        &self.cancel,
                        || {
                            started_call = true;
                            notice.on_llm_start();
                        },
                        None,
                    );
                    if started_call {
                        self.notice.on_llm_end();
                        self.ran_llm = true;
                        self.processed_chunks += 1;
                        self.llm_ms = self.llm_ms.saturating_add(elapsed_ms(started));
                    }
                    match res {
                        Ok(result) => {
                            if result.applied {
                                self.any_mode_applied = true;
                            }
                            accumulate_usage(&mut self.token_usage, result.token_usage);
                            self.outputs.push(result.text);
                        }
                        Err(err) => {
                            self.failure = Some(err);
                            break;
                        }
                    }
                }
            }
        }
    }

    fn into_outcome(self) -> IncrementalOutcome {
        IncrementalOutcome {
            text: join_text_pieces(&self.outputs),
            corrected: self.any_corrected,
            mode_applied: self.any_mode_applied,
            token_usage: self.token_usage,
            llm_ms: self.ran_llm.then_some(self.llm_ms),
            failure: self.failure,
        }
    }
}

#[cfg(test)]
#[path = "chunk_llm_tests.rs"]
mod tests;
