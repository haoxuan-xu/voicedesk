mod support;

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use dictation_api::{AsrEngine, AsrSession, AudioCaptureSession, AudioSource, TextInjector};
use dictation_types::{
    AppError, AppResult, AsrCaps, AsrOptions, AudioCaptureConfig, AudioChunk, AudioDevice,
    ErrorKind, InputLevel, InsertMethod, InsertOutcome, ProviderId, Transcript,
};
use pipeline::{DictationPipeline, PipelineDeps, PipelineEvent, SpeechSplitter};
use support::live::RecordingInjector;
use support::streaming::partial_transcript;
use support::{Setup, heard, request, wait_until};

#[test]
fn batch_piece_failure_keeps_earlier_and_later_pieces_and_inserts_them() {
    let mut setup = Setup::saying(vec![
        heard("First sentence.", ""),
        Err(AppError::asr("middle chunk failed")),
        heard("Third sentence.", ""),
    ]);
    setup.streaming = true;
    let (mut pipeline, log) = setup.build();

    pipeline.start(request("en", false)).unwrap();
    wait_until(|| log.lock().unwrap().recognised == 3);
    let outcome = pipeline
        .finish()
        .expect("partial recognition failure must keep recognised text");

    assert_eq!(
        outcome.transcript.final_text.as_deref(),
        Some("First sentence. Third sentence.")
    );
    assert_eq!(
        log.lock().unwrap().inserted[0].0,
        "First sentence. Third sentence."
    );
}

#[test]
fn batch_rest_multi_piece_failure_keeps_recognised_pieces_and_copies_when_insert_fails() {
    let mut setup = Setup::saying(vec![
        heard("Part one.", ""),
        Err(AppError::asr("second piece failed")),
        heard("Part three.", ""),
    ]);
    setup.inserts = false;
    setup.copies = true;
    let (mut pipeline, log) = setup.build();

    pipeline.start(request("en", false)).unwrap();
    let outcome = pipeline
        .finish()
        .expect("recognised pieces should fall back to clipboard");
    assert!(outcome.insert.unwrap().fallback_to_clipboard);
    assert_eq!(log.lock().unwrap().copied, ["Part one. Part three."]);
}

#[test]
fn ahead_recognition_failure_only_drops_preview_and_final_rest_still_succeeds() {
    let speech = vec![0.5; 16];
    let silence = vec![0.0; 16];
    let mut setup = Setup::saying(vec![
        Err(AppError::asr("ahead preview failed")),
        heard("Final words.", ""),
    ]);
    setup.heard = Some(vec![speech, silence]);
    let (mut pipeline, log) = setup.build();

    let mut req = request("en", false);
    req.output = dictation_types::OutputTiming::Live;
    pipeline.start(req).unwrap();
    wait_until(|| log.lock().unwrap().recognised >= 1);
    let outcome = pipeline
        .finish()
        .expect("ahead failure must not break final recognition");
    assert_eq!(
        outcome.transcript.final_text.as_deref(),
        Some("Final words.")
    );
    assert_eq!(log.lock().unwrap().inserted[0].0, "Final words.");
}

struct FailingAudio {
    chunks: Vec<AppResult<Vec<f32>>>,
}

struct FailingCapture {
    items: VecDeque<AppResult<Vec<f32>>>,
    failed: bool,
}

impl AudioCaptureSession for FailingCapture {
    fn read_chunk(&mut self, wait: Duration) -> AppResult<Option<AudioChunk>> {
        if let Some(next) = self.items.pop_front() {
            return match next {
                Ok(samples) => Ok(Some(AudioChunk::new(samples, 16_000, 1))),
                Err(err) => {
                    self.failed = true;
                    Err(err)
                }
            };
        }
        std::thread::sleep(wait);
        Ok(None)
    }

    fn stop(&mut self) -> AppResult<AudioChunk> {
        if self.failed {
            return Err(AppError::audio("device already stopped after error"));
        }
        Ok(AudioChunk::new(Vec::new(), 16_000, 1))
    }

    fn cancel(&mut self) -> AppResult<()> {
        Ok(())
    }

    fn is_active(&self) -> bool {
        !self.failed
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

impl AudioSource for FailingAudio {
    fn list_devices(&self) -> AppResult<Vec<AudioDevice>> {
        Ok(Vec::new())
    }

    fn start_capture(
        &self,
        _config: AudioCaptureConfig,
    ) -> AppResult<Box<dyn AudioCaptureSession>> {
        Ok(Box::new(FailingCapture {
            items: self.chunks.clone().into(),
            failed: false,
        }))
    }
}

struct WholeSplitter;

impl SpeechSplitter for WholeSplitter {
    fn split(&self, recording: &AudioChunk) -> AppResult<Vec<AudioChunk>> {
        Ok(if recording.samples.is_empty() {
            Vec::new()
        } else {
            vec![recording.clone()]
        })
    }

    fn finished_until(&self, _pending: &AudioChunk) -> AppResult<Option<usize>> {
        Ok(None)
    }
}

struct CountingEngine {
    seen_samples: Arc<Mutex<Vec<usize>>>,
    reply: String,
}

struct CountingSession {
    seen_samples: Arc<Mutex<Vec<usize>>>,
    reply: String,
    samples: usize,
}

impl AsrSession for CountingSession {
    fn push_audio(&mut self, samples: &[f32]) -> AppResult<Option<Transcript>> {
        self.samples += samples.len();
        Ok(None)
    }

    fn finish(&mut self) -> AppResult<Transcript> {
        self.seen_samples.lock().unwrap().push(self.samples);
        heard(&self.reply, "")
    }
}

impl AsrEngine for CountingEngine {
    fn id(&self) -> ProviderId {
        ProviderId::new("counting")
    }

    fn capabilities(&self) -> AsrCaps {
        AsrCaps::new(Vec::new(), 16_000, true)
    }

    fn start(&self, _opts: AsrOptions) -> AppResult<Box<dyn AsrSession>> {
        Ok(Box::new(CountingSession {
            seen_samples: Arc::clone(&self.seen_samples),
            reply: self.reply.clone(),
            samples: 0,
        }))
    }
}

struct CaptureInjector(Arc<Mutex<Vec<String>>>);

impl TextInjector for CaptureInjector {
    fn insert(&self, text: &str, method: InsertMethod) -> AppResult<InsertOutcome> {
        self.0.lock().unwrap().push(text.to_owned());
        Ok(InsertOutcome::success(method))
    }
}

#[test]
fn recording_error_emits_recording_ended_immediately_and_keeps_recorded_audio() {
    let seen_samples = Arc::new(Mutex::new(Vec::new()));
    let inserted = Arc::new(Mutex::new(Vec::new()));
    let events = Arc::new(Mutex::new(Vec::new()));

    let mut pipeline = DictationPipeline::new(PipelineDeps {
        audio: Arc::new(FailingAudio {
            chunks: vec![
                Ok(vec![0.4; 160]),
                Ok(vec![0.4; 160]),
                Err(AppError::audio("microphone stream error")),
            ],
        }),
        splitter: Arc::new(WholeSplitter),
        engine: Arc::new(CountingEngine {
            seen_samples: Arc::clone(&seen_samples),
            reply: "Recorded before error".to_owned(),
        }),
        injector: Arc::new(CaptureInjector(Arc::clone(&inserted))),
        llm: None,
    });
    let events_ref = Arc::clone(&events);
    pipeline.set_listener(Arc::new(move |event| {
        events_ref.lock().unwrap().push(event.clone());
    }));

    pipeline.start(request("en", false)).unwrap();
    wait_until(|| {
        events
            .lock()
            .unwrap()
            .iter()
            .any(|e| matches!(e, PipelineEvent::RecordingEnded { .. }))
    });
    let ended_reason = events.lock().unwrap().iter().find_map(|e| match e {
        PipelineEvent::RecordingEnded { reason, .. } => Some(reason.clone()),
        _ => None,
    });
    assert_eq!(
        ended_reason
            .expect("RecordingEnded must fire immediately on read error")
            .kind,
        ErrorKind::AudioDevice
    );

    let outcome = pipeline
        .finish()
        .expect("already-recorded audio must still be recognised and inserted");
    assert_eq!(
        outcome.transcript.final_text.as_deref(),
        Some("Recorded before error")
    );
    assert_eq!(*seen_samples.lock().unwrap(), [320]);
    assert_eq!(*inserted.lock().unwrap(), ["Recorded before error"]);
}

#[test]
fn recording_error_before_any_audio_emits_recording_ended_and_fails_cleanly() {
    let seen_samples = Arc::new(Mutex::new(Vec::new()));
    let inserted = Arc::new(Mutex::new(Vec::new()));
    let events = Arc::new(Mutex::new(Vec::new()));

    let mut pipeline = DictationPipeline::new(PipelineDeps {
        audio: Arc::new(FailingAudio {
            chunks: vec![Err(AppError::audio("microphone failed at start"))],
        }),
        splitter: Arc::new(WholeSplitter),
        engine: Arc::new(CountingEngine {
            seen_samples,
            reply: "Should not run".to_owned(),
        }),
        injector: Arc::new(CaptureInjector(Arc::clone(&inserted))),
        llm: None,
    });
    let events_ref = Arc::clone(&events);
    pipeline.set_listener(Arc::new(move |event| {
        events_ref.lock().unwrap().push(event.clone());
    }));

    pipeline.start(request("en", false)).unwrap();
    wait_until(|| {
        events
            .lock()
            .unwrap()
            .iter()
            .any(|e| matches!(e, PipelineEvent::RecordingEnded { .. }))
    });
    assert!(
        events
            .lock()
            .unwrap()
            .iter()
            .any(|e| matches!(e, PipelineEvent::RecordingEnded { reason, .. } if reason.kind == ErrorKind::AudioDevice)),
        "RecordingEnded must fire even when read fails before any audio"
    );
    let err = pipeline
        .finish()
        .expect_err("error with no recorded audio must fail");
    assert_eq!(err.kind, ErrorKind::AudioDevice);
    assert!(inserted.lock().unwrap().is_empty());
}

struct FailingStreamEngine;

struct FailingStreamSession {
    pushes: usize,
}

impl AsrSession for FailingStreamSession {
    fn push_audio(&mut self, samples: &[f32]) -> AppResult<Option<Transcript>> {
        if samples.is_empty() {
            return Ok(None);
        }
        self.pushes += 1;
        if self.pushes == 1 {
            Ok(Some(partial_transcript(&["Hello."], Some("world"))))
        } else {
            Err(AppError::asr("stream dropped mid-utterance"))
        }
    }

    fn finish(&mut self) -> AppResult<Transcript> {
        Err(AppError::asr("stream dropped on finish"))
    }
}

impl AsrEngine for FailingStreamEngine {
    fn id(&self) -> ProviderId {
        ProviderId::new("failing-stream")
    }

    fn capabilities(&self) -> AsrCaps {
        let mut caps = AsrCaps::new(Vec::new(), 16_000, true);
        caps.supports_streaming = true;
        caps
    }

    fn start(&self, _opts: AsrOptions) -> AppResult<Box<dyn AsrSession>> {
        Ok(Box::new(FailingStreamSession { pushes: 0 }))
    }
}

#[test]
fn streaming_mid_session_failure_preserves_and_inserts_recognised_text() {
    let (injector, inj_state) = RecordingInjector::new();
    let events = Arc::new(Mutex::new(Vec::new()));
    let mut pipeline = DictationPipeline::new(PipelineDeps {
        audio: Arc::new(FailingAudio {
            chunks: vec![Ok(vec![0.2; 320]), Ok(vec![0.2; 320])],
        }),
        splitter: Arc::new(WholeSplitter),
        engine: Arc::new(FailingStreamEngine),
        injector,
        llm: None,
    });
    let events_ref = Arc::clone(&events);
    pipeline.set_listener(Arc::new(move |event| {
        events_ref.lock().unwrap().push(event.clone());
    }));

    pipeline.start(request("en", false)).unwrap();
    wait_until(|| {
        events
            .lock()
            .unwrap()
            .iter()
            .any(|e| matches!(e, PipelineEvent::Partial { .. }))
    });
    let outcome = pipeline
        .finish()
        .expect("recognised streaming text must be preserved on mid-stream error");
    assert_eq!(
        outcome.transcript.final_text.as_deref(),
        Some("Hello. world")
    );
    assert_eq!(inj_state.lock().unwrap().screen, "Hello. world");
}
