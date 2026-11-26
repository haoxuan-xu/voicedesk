#![allow(dead_code)]

use std::collections::VecDeque;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use dictation_api::{
    AsrEngine, AsrSession, AudioCaptureSession, AudioSource, LlmEngine, TextInjector,
};
use dictation_types::{
    AppError, AppResult, AsrCaps, AsrOptions, AudioCaptureConfig, AudioChunk, AudioDevice,
    InputLevel, InsertMethod, InsertOutcome, ProviderId, Transcript,
};
use pipeline::{DictationPipeline, PipelineDeps, PipelineEvent, SpeechSplitter};

/// Sample markers used by `ControlledSplitter`: `0.0` is silence, `0.5` is un-cut speech,
/// `1.0` marks a cut boundary so tests step cut vs ahead without timing assumptions.
pub const SILENCE_SAMPLE: f32 = 0.0;
pub const SPEECH_SAMPLE: f32 = 0.5;
pub const CUT_SAMPLE: f32 = 1.0;

struct SteppedAudio {
    receiver: Mutex<Option<Receiver<Vec<f32>>>>,
}

struct SteppedSession {
    receiver: Receiver<Vec<f32>>,
}

impl AudioCaptureSession for SteppedSession {
    fn read_chunk(&mut self, wait: Duration) -> AppResult<Option<AudioChunk>> {
        match self.receiver.recv_timeout(wait) {
            Ok(samples) => Ok(Some(AudioChunk::new(samples, 16_000, 1))),
            Err(_) => Ok(None),
        }
    }

    fn stop(&mut self) -> AppResult<AudioChunk> {
        let mut left = Vec::new();
        while let Ok(samples) = self.receiver.try_recv() {
            left.extend(samples);
        }
        Ok(AudioChunk::new(left, 16_000, 1))
    }

    fn cancel(&mut self) -> AppResult<()> {
        Ok(())
    }

    fn is_active(&self) -> bool {
        true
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

impl AudioSource for SteppedAudio {
    fn list_devices(&self) -> AppResult<Vec<AudioDevice>> {
        Ok(Vec::new())
    }

    fn start_capture(
        &self,
        _config: AudioCaptureConfig,
    ) -> AppResult<Box<dyn AudioCaptureSession>> {
        let receiver = self
            .receiver
            .lock()
            .unwrap()
            .take()
            .expect("one stepped session per test");
        Ok(Box::new(SteppedSession { receiver }))
    }
}

struct ControlledSplitter;

impl SpeechSplitter for ControlledSplitter {
    fn split(&self, recording: &AudioChunk) -> AppResult<Vec<AudioChunk>> {
        let has_speech = recording
            .samples
            .iter()
            .any(|&sample| sample != SILENCE_SAMPLE);
        Ok(if has_speech {
            vec![recording.clone()]
        } else {
            Vec::new()
        })
    }

    fn finished_until(&self, pending: &AudioChunk) -> AppResult<Option<usize>> {
        Ok(pending
            .samples
            .iter()
            .rposition(|&sample| sample == CUT_SAMPLE)
            .map(|idx| idx + 1))
    }
}

struct NoopInjector;

impl TextInjector for NoopInjector {
    fn insert(&self, _text: &str, method: InsertMethod) -> AppResult<InsertOutcome> {
        Ok(InsertOutcome::success(method))
    }

    fn replace_pending(&self, _previous: &str, _next: &str) -> AppResult<InsertOutcome> {
        Ok(InsertOutcome::success(InsertMethod::SimulatedTyping))
    }
}

pub struct Gate {
    /// `(entered, released)` guarded by one mutex so one condvar notifies both transitions.
    state: Mutex<(bool, bool)>,
    notify: Condvar,
}

impl Gate {
    pub fn new() -> Self {
        Self {
            state: Mutex::new((false, false)),
            notify: Condvar::new(),
        }
    }

    pub fn enter_and_wait(&self) {
        let mut state = self.state.lock().unwrap();
        state.0 = true;
        self.notify.notify_all();
        while !state.1 {
            state = self.notify.wait(state).unwrap();
        }
    }

    pub fn wait_entered(&self) {
        let mut state = self.state.lock().unwrap();
        while !state.0 {
            state = self.notify.wait(state).unwrap();
        }
    }

    pub fn release(&self) {
        let mut state = self.state.lock().unwrap();
        state.1 = true;
        self.notify.notify_all();
    }
}

pub type ScriptedReply = (AppResult<Transcript>, Option<Arc<Gate>>);

pub struct SteppedHarness {
    pub pipeline: DictationPipeline,
    pub audio: Sender<Vec<f32>>,
    pub events: Arc<Mutex<Vec<PipelineEvent>>>,
    pub calls: Arc<Mutex<usize>>,
}

struct ScriptedEngine {
    replies: Mutex<VecDeque<ScriptedReply>>,
    calls: Arc<Mutex<usize>>,
    active_gate: Arc<Mutex<Option<Arc<Gate>>>>,
}

struct ScriptedSession {
    reply: Option<ScriptedReply>,
    calls: Arc<Mutex<usize>>,
    active_gate: Arc<Mutex<Option<Arc<Gate>>>>,
}

impl AsrSession for ScriptedSession {
    fn push_audio(&mut self, _samples: &[f32]) -> AppResult<Option<Transcript>> {
        Ok(None)
    }

    fn finish(&mut self) -> AppResult<Transcript> {
        let (reply, gate) = self.reply.take().expect("one scripted reply per call");
        if let Some(gate) = gate {
            *self.active_gate.lock().unwrap() = Some(Arc::clone(&gate));
            gate.enter_and_wait();
            *self.active_gate.lock().unwrap() = None;
        }
        *self.calls.lock().unwrap() += 1;
        reply
    }
}

impl AsrEngine for ScriptedEngine {
    fn id(&self) -> ProviderId {
        ProviderId::new("scripted")
    }

    fn capabilities(&self) -> AsrCaps {
        AsrCaps::new(Vec::new(), 16_000, true)
    }

    fn start(&self, _opts: AsrOptions) -> AppResult<Box<dyn AsrSession>> {
        Ok(Box::new(ScriptedSession {
            reply: self.replies.lock().unwrap().pop_front(),
            calls: Arc::clone(&self.calls),
            active_gate: Arc::clone(&self.active_gate),
        }))
    }

    fn interrupt(&self) {
        if let Some(gate) = self.active_gate.lock().unwrap().as_ref() {
            gate.release();
        }
    }
}

pub fn stepped_pipeline(replies: Vec<ScriptedReply>) -> SteppedHarness {
    stepped_pipeline_with(replies, Arc::new(NoopInjector), None, true)
}

pub fn stepped_pipeline_with(
    replies: Vec<ScriptedReply>,
    injector: Arc<dyn TextInjector>,
    llm: Option<Arc<dyn LlmEngine>>,
    attach_listener: bool,
) -> SteppedHarness {
    let (audio, rx) = mpsc::channel();
    let calls = Arc::new(Mutex::new(0));
    let events = Arc::new(Mutex::new(Vec::new()));
    let mut pipeline = DictationPipeline::new(PipelineDeps {
        audio: Arc::new(SteppedAudio {
            receiver: Mutex::new(Some(rx)),
        }),
        splitter: Arc::new(ControlledSplitter),
        engine: Arc::new(ScriptedEngine {
            replies: Mutex::new(replies.into()),
            calls: Arc::clone(&calls),
            active_gate: Arc::new(Mutex::new(None)),
        }),
        injector,
        llm,
    });
    if attach_listener {
        let recorded = Arc::clone(&events);
        pipeline.set_listener(Arc::new(move |event: &PipelineEvent| {
            recorded.lock().unwrap().push(event.clone());
        }));
    }
    SteppedHarness {
        pipeline,
        audio,
        events,
        calls,
    }
}
