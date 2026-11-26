#![allow(dead_code)]

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use dictation_api::{BoxStream, LlmEngine};
use dictation_types::{AppError, AppResult, LlmCaps, LlmChunk, LlmRequest, ProviderId};
use pipeline::{CorrectionRequest, CorrectionTuning, PipelineConfig};

pub fn bundled_correction_tuning() -> CorrectionTuning {
    PipelineConfig::bundled().unwrap().correction
}

pub fn correction_request(prompt: &str) -> CorrectionRequest {
    CorrectionRequest::new(prompt, bundled_correction_tuning())
}

/// Gate used by blocking fake LLMs so tests synchronize without flaky sleeps.
#[derive(Default)]
pub struct Gate {
    entered: Mutex<bool>,
    entered_cv: Condvar,
    released: Mutex<bool>,
    released_cv: Condvar,
    exited: Mutex<bool>,
    exited_cv: Condvar,
}

impl Gate {
    pub fn mark_entered(&self) {
        *self.entered.lock().unwrap() = true;
        self.entered_cv.notify_all();
    }

    pub fn wait_entered(&self) {
        let mut entered = self.entered.lock().unwrap();
        while !*entered {
            entered = self.entered_cv.wait(entered).unwrap();
        }
    }

    pub fn wait_released(&self, max: Duration) {
        let released = self.released.lock().unwrap();
        let _ = self
            .released_cv
            .wait_timeout_while(released, max, |flag| !*flag)
            .unwrap();
    }

    pub fn release(&self) {
        *self.released.lock().unwrap() = true;
        self.released_cv.notify_all();
    }

    pub fn mark_exited(&self) {
        *self.exited.lock().unwrap() = true;
        self.exited_cv.notify_all();
    }

    pub fn wait_exited(&self) {
        let mut exited = self.exited.lock().unwrap();
        while !*exited {
            exited = self.exited_cv.wait(exited).unwrap();
        }
    }
}

type ReplyFn = dyn Fn(&LlmRequest) -> AppResult<Vec<AppResult<LlmChunk>>> + Send + Sync;

/// Fake LLM that records requests and replies with a configured outcome.
pub struct RecordingLlm {
    requests: Mutex<Vec<LlmRequest>>,
    reply: Box<ReplyFn>,
}

impl RecordingLlm {
    pub fn replying(
        reply: impl Fn(&LlmRequest) -> AppResult<Vec<AppResult<LlmChunk>>> + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            requests: Mutex::new(Vec::new()),
            reply: Box::new(reply),
        })
    }

    pub fn calls(&self) -> Vec<LlmRequest> {
        self.requests.lock().unwrap().clone()
    }
}

impl LlmEngine for RecordingLlm {
    fn id(&self) -> ProviderId {
        ProviderId::new("recording-llm")
    }

    fn capabilities(&self) -> LlmCaps {
        LlmCaps::new(true, true)
    }

    fn complete(&self, req: LlmRequest) -> AppResult<BoxStream<'_, AppResult<LlmChunk>>> {
        let items = (self.reply)(&req)?;
        self.requests.lock().unwrap().push(req);
        Ok(Box::new(items.into_iter()))
    }
}

/// Blocks inside `complete()` until the gate is released.
pub struct BlockingCompleteLlm {
    pub gate: Arc<Gate>,
}

impl LlmEngine for BlockingCompleteLlm {
    fn id(&self) -> ProviderId {
        ProviderId::new("blocking-complete")
    }

    fn capabilities(&self) -> LlmCaps {
        LlmCaps::new(true, true)
    }

    fn complete(&self, _req: LlmRequest) -> AppResult<BoxStream<'_, AppResult<LlmChunk>>> {
        self.gate.mark_entered();
        self.gate.wait_released(Duration::from_secs(5));
        self.gate.mark_exited();
        Ok(Box::new(std::iter::once(Ok(LlmChunk::text(
            "We meet at 3 pm",
        )))))
    }
}

/// Yields one chunk, blocks on the second until `gate` is released, and tracks whether a third
/// chunk is ever pulled or the stream is dropped.
pub struct BlockingStreamLlm {
    pub gate: Arc<Gate>,
    pub chunks_pulled: Arc<AtomicUsize>,
    pub stream_dropped: Arc<AtomicBool>,
    pub calls: AtomicUsize,
    pub second_reply: Option<String>,
}

struct BlockingStream {
    step: usize,
    gate: Arc<Gate>,
    chunks_pulled: Arc<AtomicUsize>,
    stream_dropped: Arc<AtomicBool>,
}

impl Drop for BlockingStream {
    fn drop(&mut self) {
        self.stream_dropped.store(true, Ordering::SeqCst);
        self.gate.mark_exited();
    }
}

impl Iterator for BlockingStream {
    type Item = AppResult<LlmChunk>;

    fn next(&mut self) -> Option<Self::Item> {
        self.step += 1;
        match self.step {
            1 => {
                self.chunks_pulled.fetch_add(1, Ordering::SeqCst);
                Some(Ok(LlmChunk::text("We meet ")))
            }
            2 => {
                self.chunks_pulled.fetch_add(1, Ordering::SeqCst);
                self.gate.mark_entered();
                self.gate.wait_released(Duration::from_secs(5));
                Some(Ok(LlmChunk::text("at 3 pm")))
            }
            3 => {
                self.chunks_pulled.fetch_add(1, Ordering::SeqCst);
                Some(Ok(LlmChunk::text(" sharp")))
            }
            _ => None,
        }
    }
}

impl LlmEngine for BlockingStreamLlm {
    fn id(&self) -> ProviderId {
        ProviderId::new("blocking-stream")
    }

    fn capabilities(&self) -> LlmCaps {
        LlmCaps::new(true, true)
    }

    fn complete(&self, _req: LlmRequest) -> AppResult<BoxStream<'_, AppResult<LlmChunk>>> {
        let call = self.calls.fetch_add(1, Ordering::SeqCst);
        if call > 0
            && let Some(reply) = &self.second_reply
        {
            return Ok(Box::new(std::iter::once(Ok(LlmChunk::text(reply.clone())))));
        }
        Ok(Box::new(BlockingStream {
            step: 0,
            gate: Arc::clone(&self.gate),
            chunks_pulled: Arc::clone(&self.chunks_pulled),
            stream_dropped: Arc::clone(&self.stream_dropped),
        }))
    }
}

/// Blocks during `complete()` or mid-stream and unblocks only when [`LlmEngine::interrupt`] is
/// called, mirroring a subprocess helper killed on interruption.
pub struct InterruptibleLlm {
    pub gate: Arc<Gate>,
    pub interrupt_calls: Arc<AtomicUsize>,
    pub block_in_complete: bool,
}

struct InterruptibleStream {
    step: usize,
    gate: Arc<Gate>,
    interrupt_calls: Arc<AtomicUsize>,
}

impl Drop for InterruptibleStream {
    fn drop(&mut self) {
        self.gate.mark_exited();
    }
}

impl Iterator for InterruptibleStream {
    type Item = AppResult<LlmChunk>;

    fn next(&mut self) -> Option<Self::Item> {
        self.step += 1;
        match self.step {
            1 => Some(Ok(LlmChunk::text("We meet "))),
            2 => {
                self.gate.mark_entered();
                self.gate.wait_released(Duration::from_secs(5));
                if self.interrupt_calls.load(Ordering::SeqCst) > 0 {
                    Some(Err(AppError::cancelled("interrupted mid-stream")))
                } else {
                    Some(Ok(LlmChunk::text("at 3 pm")))
                }
            }
            _ => None,
        }
    }
}

impl LlmEngine for InterruptibleLlm {
    fn id(&self) -> ProviderId {
        ProviderId::new("interruptible-llm")
    }

    fn capabilities(&self) -> LlmCaps {
        LlmCaps::new(true, true)
    }

    fn interrupt(&self) {
        self.interrupt_calls.fetch_add(1, Ordering::SeqCst);
        self.gate.release();
    }

    fn complete(&self, _req: LlmRequest) -> AppResult<BoxStream<'_, AppResult<LlmChunk>>> {
        if self.block_in_complete {
            self.gate.mark_entered();
            self.gate.wait_released(Duration::from_secs(5));
            self.gate.mark_exited();
            if self.interrupt_calls.load(Ordering::SeqCst) > 0 {
                return Err(AppError::cancelled("interrupted during complete"));
            }
            return Ok(Box::new(std::iter::once(Ok(LlmChunk::text(
                "We meet at 3 pm",
            )))));
        }
        Ok(Box::new(InterruptibleStream {
            step: 0,
            gate: Arc::clone(&self.gate),
            interrupt_calls: Arc::clone(&self.interrupt_calls),
        }))
    }
}
