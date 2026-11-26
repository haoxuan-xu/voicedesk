use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::{self, ThreadId};
use std::time::{Duration, Instant};

use dictation_api::{AsrEngine, AsrSession, AudioCaptureSession, AudioSource, TextInjector};
use dictation_types::{
    AppError, AppResult, AsrCaps, AsrOptions, AudioCaptureConfig, AudioChunk, InputLevel,
    InsertMethod, InsertOutcome, ProviderId, Transcript,
};
use pipeline::{PipelineEvent, SpeechSplitter};
use serde::Serialize;

const FINGERPRINT_SAMPLES: usize = 16;

#[derive(Debug, Clone)]
pub(super) struct RawFinishedUntil {
    pub(super) enter: Instant,
    pub(super) exit: Instant,
    pub(super) cut_at: Option<usize>,
}

#[derive(Debug, Clone)]
pub(super) struct RawSplitCall {
    pub(super) enter: Instant,
    pub(super) exit: Instant,
    pub(super) thread: ThreadId,
    pub(super) input_frames: usize,
    pub(super) prefix: Vec<f32>,
    pub(super) suffix: Vec<f32>,
    pub(super) piece_frames: Vec<usize>,
}

#[derive(Debug, Clone)]
pub(super) struct RawAsrCall {
    pub(super) enter: Instant,
    pub(super) exit: Instant,
    pub(super) frames: usize,
    pub(super) prefix: Vec<f32>,
    pub(super) suffix: Vec<f32>,
    pub(super) model_load_ms: Option<u64>,
    pub(super) engine_asr_ms: Option<u64>,
    pub(super) text: String,
}

#[derive(Debug, Clone)]
pub(super) struct RawInjectEvent {
    pub(super) at: Instant,
    pub(super) screen_chars: usize,
}

#[derive(Default)]
pub(super) struct TraceStore {
    pub(super) recorder_thread: Option<ThreadId>,
    pub(super) capture_started: Option<Instant>,
    pub(super) last_chunk_emitted: Option<Instant>,
    pub(super) session_stop_enter: Option<Instant>,
    pub(super) session_stop_exit: Option<Instant>,
    pub(super) session_stop_samples: usize,
    pub(super) finished_until: Vec<RawFinishedUntil>,
    pub(super) splits: Vec<RawSplitCall>,
    pub(super) asr_calls: Vec<RawAsrCall>,
    pub(super) injections: Vec<RawInjectEvent>,
    pub(super) partial_events: usize,
    pub(super) screen_text: String,
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn edge_fingerprint(samples: &[f32]) -> (Vec<f32>, Vec<f32>) {
    let take = samples.len().min(FINGERPRINT_SAMPLES);
    let prefix = samples[..take].to_vec();
    let suffix = samples[samples.len() - take..].to_vec();
    (prefix, suffix)
}

/// Locates a slice inside `haystack` using its exact length and leading/trailing sample
/// fingerprints. Runs offline after timing completes so tracing adds negligible overhead.
pub(super) fn locate_by_fingerprint(
    haystack: &[f32],
    len: usize,
    prefix: &[f32],
    suffix: &[f32],
) -> Option<(usize, usize)> {
    if len == 0 || len > haystack.len() || prefix.is_empty() || suffix.is_empty() {
        return None;
    }
    let last_start = haystack.len() - len;
    for start in 0..=last_start {
        let end = start + len;
        if haystack[start..start + prefix.len()] == *prefix
            && haystack[end - suffix.len()..end] == *suffix
        {
            return Some((start, end));
        }
    }
    None
}

pub(super) struct DoneSignal {
    state: Mutex<bool>,
    ready: Condvar,
}

impl DoneSignal {
    pub(super) fn new() -> Self {
        Self {
            state: Mutex::new(false),
            ready: Condvar::new(),
        }
    }

    pub(super) fn mark_done(&self) {
        let mut done = lock(&self.state);
        *done = true;
        self.ready.notify_all();
    }

    pub(super) fn wait(&self) {
        let mut done = lock(&self.state);
        while !*done {
            done = self
                .ready
                .wait(done)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }
}

/// Emits pre-recorded samples at real-time pace (`chunk_interval` per chunk), starting the first
/// chunk after one full interval to match hardware capture buffering.
pub(super) struct RealtimeAudioSource {
    pub(super) samples: Arc<Vec<f32>>,
    pub(super) sample_rate_hz: u32,
    pub(super) chunk_frames: usize,
    pub(super) chunk_interval: Duration,
    pub(super) done: Arc<DoneSignal>,
    pub(super) trace: Arc<Mutex<TraceStore>>,
}

struct RealtimeAudioSession {
    samples: Arc<Vec<f32>>,
    sample_rate_hz: u32,
    chunk_frames: usize,
    chunk_interval: Duration,
    cursor: usize,
    next_emit: Instant,
    active: bool,
    done: Arc<DoneSignal>,
    trace: Arc<Mutex<TraceStore>>,
}

impl AudioSource for RealtimeAudioSource {
    fn list_devices(&self) -> AppResult<Vec<dictation_types::AudioDevice>> {
        Ok(Vec::new())
    }

    fn start_capture(
        &self,
        _config: AudioCaptureConfig,
    ) -> AppResult<Box<dyn AudioCaptureSession>> {
        let started = Instant::now();
        lock(&self.trace).capture_started = Some(started);
        Ok(Box::new(RealtimeAudioSession {
            samples: Arc::clone(&self.samples),
            sample_rate_hz: self.sample_rate_hz,
            chunk_frames: self.chunk_frames,
            chunk_interval: self.chunk_interval,
            cursor: 0,
            next_emit: started + self.chunk_interval,
            active: true,
            done: Arc::clone(&self.done),
            trace: Arc::clone(&self.trace),
        }))
    }
}

impl AudioCaptureSession for RealtimeAudioSession {
    fn read_chunk(&mut self, timeout: Duration) -> AppResult<Option<AudioChunk>> {
        {
            let mut trace = lock(&self.trace);
            if trace.recorder_thread.is_none() {
                trace.recorder_thread = Some(thread::current().id());
            }
        }
        if !self.active {
            return Ok(None);
        }
        if self.cursor >= self.samples.len() {
            self.done.mark_done();
            thread::sleep(timeout.min(Duration::from_millis(2)));
            return Ok(None);
        }
        let now = Instant::now();
        if self.next_emit > now {
            let wait = (self.next_emit - now).min(timeout);
            thread::sleep(wait);
            if Instant::now() < self.next_emit {
                return Ok(None);
            }
        }
        let end = (self.cursor + self.chunk_frames).min(self.samples.len());
        let piece = self.samples[self.cursor..end].to_vec();
        self.cursor = end;
        self.next_emit += self.chunk_interval;
        if self.cursor >= self.samples.len() {
            lock(&self.trace).last_chunk_emitted = Some(Instant::now());
            self.done.mark_done();
        }
        Ok(Some(AudioChunk::new(piece, self.sample_rate_hz, 1)))
    }

    fn stop(&mut self) -> AppResult<AudioChunk> {
        let enter = Instant::now();
        self.active = false;
        let rest = if self.cursor < self.samples.len() {
            let slice = self.samples[self.cursor..].to_vec();
            self.cursor = self.samples.len();
            slice
        } else {
            Vec::new()
        };
        let exit = Instant::now();
        let mut trace = lock(&self.trace);
        trace.session_stop_enter = Some(enter);
        trace.session_stop_exit = Some(exit);
        trace.session_stop_samples = rest.len();
        Ok(AudioChunk::new(rest, self.sample_rate_hz, 1))
    }

    fn cancel(&mut self) -> AppResult<()> {
        self.active = false;
        Ok(())
    }

    fn is_active(&self) -> bool {
        self.active
    }

    fn interruption(&self) -> Option<AppError> {
        None
    }

    fn dropouts(&self) -> u32 {
        0
    }

    fn level(&self) -> InputLevel {
        InputLevel::new()
    }
}

pub(super) struct TracingSplitter {
    pub(super) inner: Arc<dyn SpeechSplitter>,
    pub(super) trace: Arc<Mutex<TraceStore>>,
}

impl SpeechSplitter for TracingSplitter {
    fn split(&self, recording: &AudioChunk) -> AppResult<Vec<AudioChunk>> {
        let enter = Instant::now();
        let result = self.inner.split(recording);
        let exit = Instant::now();
        let piece_frames = result
            .as_ref()
            .map(|pieces| pieces.iter().map(|p| p.samples.len()).collect())
            .unwrap_or_default();
        let (prefix, suffix) = edge_fingerprint(&recording.samples);
        lock(&self.trace).splits.push(RawSplitCall {
            enter,
            exit,
            thread: thread::current().id(),
            input_frames: recording.samples.len(),
            prefix,
            suffix,
            piece_frames,
        });
        result
    }

    fn finished_until(&self, pending: &AudioChunk) -> AppResult<Option<usize>> {
        let enter = Instant::now();
        let result = self.inner.finished_until(pending);
        let exit = Instant::now();
        let cut_at = result.as_ref().ok().copied().flatten();
        lock(&self.trace).finished_until.push(RawFinishedUntil {
            enter,
            exit,
            cut_at,
        });
        result
    }
}

pub(super) struct TracingAsrEngine {
    pub(super) inner: Arc<dyn AsrEngine>,
    pub(super) trace: Arc<Mutex<TraceStore>>,
}

impl AsrEngine for TracingAsrEngine {
    fn id(&self) -> ProviderId {
        self.inner.id()
    }

    fn capabilities(&self) -> AsrCaps {
        self.inner.capabilities()
    }

    fn interrupt(&self) {
        self.inner.interrupt();
    }

    fn start(&self, opts: AsrOptions) -> AppResult<Box<dyn AsrSession>> {
        self.inner.start(opts)
    }

    fn transcribe(&self, audio: &[f32], options: AsrOptions) -> AppResult<Transcript> {
        let enter = Instant::now();
        let result = self.inner.transcribe(audio, options);
        let exit = Instant::now();
        let (prefix, suffix) = edge_fingerprint(audio);
        let (model_load_ms, engine_asr_ms, text) = match &result {
            Ok(transcript) => (
                transcript
                    .timings
                    .stages
                    .iter()
                    .find(|t| t.stage == "model_load")
                    .map(|t| t.ms),
                transcript
                    .timings
                    .stages
                    .iter()
                    .find(|t| t.stage == "asr")
                    .map(|t| t.ms),
                transcript.raw_text.clone(),
            ),
            Err(err) => (None, None, format!("<err: {err}>")),
        };
        lock(&self.trace).asr_calls.push(RawAsrCall {
            enter,
            exit,
            frames: audio.len(),
            prefix,
            suffix,
            model_load_ms,
            engine_asr_ms,
            text,
        });
        result
    }
}

pub(super) struct TracingInjector {
    pub(super) trace: Arc<Mutex<TraceStore>>,
}

impl TextInjector for TracingInjector {
    fn insert(&self, text: &str, method: InsertMethod) -> AppResult<InsertOutcome> {
        let at = Instant::now();
        let mut trace = lock(&self.trace);
        trace.screen_text.push_str(text);
        let screen_chars = trace.screen_text.chars().count();
        trace.injections.push(RawInjectEvent { at, screen_chars });
        Ok(InsertOutcome::success(method))
    }

    fn replace_pending(&self, previous: &str, next: &str) -> AppResult<InsertOutcome> {
        let at = Instant::now();
        let mut trace = lock(&self.trace);
        if let Some(prefix) = trace.screen_text.strip_suffix(previous) {
            let mut updated = prefix.to_owned();
            updated.push_str(next);
            trace.screen_text = updated;
        } else {
            trace.screen_text.push_str(next);
        }
        let screen_chars = trace.screen_text.chars().count();
        trace.injections.push(RawInjectEvent { at, screen_chars });
        Ok(InsertOutcome::success(InsertMethod::SimulatedTyping))
    }
}

pub(super) fn record_pipeline_event(trace: &Arc<Mutex<TraceStore>>, event: &PipelineEvent) {
    if matches!(event, PipelineEvent::Partial { .. }) {
        lock(trace).partial_events += 1;
    }
}

#[derive(Debug, Clone, Serialize)]
pub(super) struct AsrCallRecord {
    pub(super) index: usize,
    pub(super) job_kind: &'static str,
    pub(super) phase: &'static str,
    pub(super) start_rel_stop_ms: f64,
    pub(super) end_rel_stop_ms: f64,
    pub(super) duration_ms: f64,
    pub(super) engine_asr_ms: Option<u64>,
    pub(super) audio_ms: f64,
    pub(super) range_secs: Option<(f64, f64)>,
    pub(super) model_load_ms: Option<u64>,
    pub(super) text: String,
}

#[derive(Debug, Clone, Serialize)]
pub(super) struct RunReport {
    pub(super) file: String,
    pub(super) duration_secs: f64,
    pub(super) languages: String,
    pub(super) output_timing: String,
    pub(super) run_index: usize,
    pub(super) stop_recorder_ms: f64,
    pub(super) wait_queued_ms: f64,
    pub(super) rest_vad_ms: f64,
    pub(super) rest_asr_ms: f64,
    pub(super) clean_ms: f64,
    pub(super) total_ms: f64,
    pub(super) rest_input_ms: f64,
    pub(super) rest_input_range_secs: Option<(f64, f64)>,
    pub(super) rest_pieces_ms: Vec<f64>,
    pub(super) cuts_triggered: usize,
    pub(super) ahead_splits: usize,
    pub(super) total_asr_calls: usize,
    pub(super) pre_stop_asr_calls: usize,
    pub(super) queued_crossing_asr_calls: usize,
    pub(super) rest_asr_calls: usize,
    pub(super) recorder_vad_calls: usize,
    pub(super) recorder_vad_total_ms: f64,
    pub(super) recorder_vad_max_ms: f64,
    pub(super) partial_events: usize,
    pub(super) inject_events: usize,
    pub(super) pre_stop_screen_chars: usize,
    pub(super) first_screen_secs: Option<f64>,
    pub(super) final_text_chars: usize,
    pub(super) screen_matches_final: bool,
    pub(super) final_text: String,
    pub(super) asr_calls: Vec<AsrCallRecord>,
}
