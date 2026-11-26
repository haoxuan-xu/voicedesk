#![allow(dead_code)]

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use dictation_api::{AsrEngine, AsrSession, AudioCaptureSession, AudioSource, TextInjector};
use dictation_types::{
    AppError, AppResult, AsrCaps, AsrOptions, AudioCaptureConfig, AudioChunk, AudioDevice,
    InputLevel, ProviderId, Transcript, TranscriptId, TranscriptSegment,
};
use pipeline::{DictationPipeline, PipelineDeps, PipelineEvent, SpeechSplitter};

use super::langs;

pub fn partial_transcript(stable: &[&str], pending: Option<&str>) -> Transcript {
    let mut segments = Vec::new();
    for text in stable {
        segments.push(
            TranscriptSegment::new((*text).to_owned(), 0, 1)
                .unwrap()
                .with_final(true),
        );
    }
    if let Some(text) = pending {
        segments.push(
            TranscriptSegment::new(text.to_owned(), 0, 1)
                .unwrap()
                .with_final(false),
        );
    }
    let raw = segments
        .iter()
        .map(|s| s.text.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    let mut transcript = Transcript::partial(TranscriptId::new("stream"), raw, langs("en"));
    transcript.segments = segments;
    transcript
}

pub fn final_transcript(stable: &[&str]) -> Transcript {
    let segments: Vec<TranscriptSegment> = stable
        .iter()
        .map(|text| {
            TranscriptSegment::new((*text).to_owned(), 0, 1)
                .unwrap()
                .with_final(true)
        })
        .collect();
    let raw = segments
        .iter()
        .map(|s| s.text.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    let mut transcript = Transcript::new(TranscriptId::new("stream"), raw, langs("en"));
    transcript.segments = segments;
    transcript
}

struct ChannelAudio {
    receiver: Mutex<Option<Receiver<Vec<f32>>>>,
}

struct ChannelCapture {
    receiver: Receiver<Vec<f32>>,
}

impl AudioCaptureSession for ChannelCapture {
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

impl AudioSource for ChannelAudio {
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
            .expect("one capture session");
        Ok(Box::new(ChannelCapture { receiver }))
    }
}

struct UnusedSplitter;

impl SpeechSplitter for UnusedSplitter {
    fn split(&self, _recording: &AudioChunk) -> AppResult<Vec<AudioChunk>> {
        panic!("streaming engines bypass pause-based splitter");
    }

    fn finished_until(&self, _pending: &AudioChunk) -> AppResult<Option<usize>> {
        panic!("streaming engines bypass pause-based splitter");
    }
}

pub struct SessionScript {
    pub push_replies: VecDeque<Option<Transcript>>,
    pub poll_replies: VecDeque<Option<Transcript>>,
    pub final_reply: Transcript,
}

pub struct StreamState {
    max_duration_secs: Option<u32>,
    scripts: Mutex<VecDeque<SessionScript>>,
    pub sessions_started: AtomicUsize,
    pub sessions_cancelled: AtomicUsize,
    pub saw_streaming_opt: AtomicBool,
    pub pushed_per_session: Mutex<Vec<usize>>,
}

struct FakeStreamingEngine {
    state: Arc<StreamState>,
}

struct FakeStreamingSession {
    state: Arc<StreamState>,
    session_index: usize,
    script: SessionScript,
    max_samples: Option<usize>,
    pushed: usize,
}

impl AsrSession for FakeStreamingSession {
    fn push_audio(&mut self, samples: &[f32]) -> AppResult<Option<Transcript>> {
        if samples.is_empty() {
            return Ok(self.script.poll_replies.pop_front().flatten());
        }
        let next = self.pushed + samples.len();
        if let Some(limit) = self.max_samples
            && next > limit
        {
            return Err(AppError::validation("session audio exceeded max duration"));
        }
        self.pushed = next;
        self.state.pushed_per_session.lock().unwrap()[self.session_index] = self.pushed;
        Ok(self.script.push_replies.pop_front().flatten())
    }

    fn finish(&mut self) -> AppResult<Transcript> {
        Ok(self.script.final_reply.clone())
    }

    fn cancel(&mut self) -> AppResult<()> {
        self.state.sessions_cancelled.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

impl AsrEngine for FakeStreamingEngine {
    fn id(&self) -> ProviderId {
        ProviderId::new("fake-streaming")
    }

    fn capabilities(&self) -> AsrCaps {
        let mut caps = AsrCaps::new(Vec::new(), 16_000, true);
        caps.supports_streaming = true;
        caps.max_duration_secs = self.state.max_duration_secs;
        caps
    }

    fn start(&self, opts: AsrOptions) -> AppResult<Box<dyn AsrSession>> {
        assert!(opts.streaming, "pipeline must request streaming options");
        self.state.saw_streaming_opt.store(true, Ordering::SeqCst);
        let idx = self.state.sessions_started.fetch_add(1, Ordering::SeqCst);
        self.state.pushed_per_session.lock().unwrap().push(0);
        let script = self
            .state
            .scripts
            .lock()
            .unwrap()
            .pop_front()
            .expect("script for session");
        let max_samples = self
            .state
            .max_duration_secs
            .map(|secs| (secs as usize) * 16_000);
        Ok(Box::new(FakeStreamingSession {
            state: Arc::clone(&self.state),
            session_index: idx,
            script,
            max_samples,
            pushed: 0,
        }))
    }
}

pub struct StreamingHarness {
    pub pipeline: DictationPipeline,
    pub audio: Sender<Vec<f32>>,
    pub events: Arc<Mutex<Vec<PipelineEvent>>>,
    pub state: Arc<StreamState>,
}

pub fn build_streaming_harness(
    scripts: Vec<SessionScript>,
    max_duration_secs: Option<u32>,
    injector: Arc<dyn TextInjector>,
) -> StreamingHarness {
    let (audio, rx) = mpsc::channel();
    let state = Arc::new(StreamState {
        max_duration_secs,
        scripts: Mutex::new(scripts.into()),
        sessions_started: AtomicUsize::new(0),
        sessions_cancelled: AtomicUsize::new(0),
        saw_streaming_opt: AtomicBool::new(false),
        pushed_per_session: Mutex::new(Vec::new()),
    });
    let events = Arc::new(Mutex::new(Vec::new()));
    let mut pipeline = DictationPipeline::new(PipelineDeps {
        audio: Arc::new(ChannelAudio {
            receiver: Mutex::new(Some(rx)),
        }),
        splitter: Arc::new(UnusedSplitter),
        engine: Arc::new(FakeStreamingEngine {
            state: Arc::clone(&state),
        }),
        injector,
        llm: None,
    });
    let recorded = Arc::clone(&events);
    pipeline.set_listener(Arc::new(move |event: &PipelineEvent| {
        recorded.lock().unwrap().push(event.clone());
    }));
    StreamingHarness {
        pipeline,
        audio,
        events,
        state,
    }
}
