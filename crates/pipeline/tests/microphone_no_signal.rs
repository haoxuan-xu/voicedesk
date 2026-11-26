use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use dictation_api::{AsrEngine, AsrSession, AudioCaptureSession, AudioSource, TextInjector};
use dictation_types::{
    AppError, AppResult, AsrCaps, AsrOptions, AudioCaptureConfig, AudioChunk, AudioDevice,
    InputLevel, InsertMethod, InsertOutcome, Language, Languages, OutputTiming, ProviderId,
    Transcript, TranscriptId, TranscriptSegment,
};
use pipeline::{
    DictationPipeline, DictationRequest, DictationState, PipelineConfig, PipelineDeps,
    PipelineEvent, SpeechSplitter,
};

struct ControllableSession {
    silent: Arc<AtomicBool>,
    spoken: Arc<Mutex<Option<Vec<f32>>>>,
}

impl AudioCaptureSession for ControllableSession {
    fn read_chunk(&mut self, wait: Duration) -> AppResult<Option<AudioChunk>> {
        if let Some(samples) = self.spoken.lock().unwrap().take() {
            self.silent.store(false, Ordering::SeqCst);
            return Ok(Some(AudioChunk::new(samples, 16_000, 1)));
        }
        thread::sleep(wait.min(Duration::from_millis(5)));
        Ok(Some(AudioChunk::new(vec![0.0_f32; 160], 16_000, 1)))
    }

    fn stop(&mut self) -> AppResult<AudioChunk> {
        let samples = self.spoken.lock().unwrap().take().unwrap_or_default();
        Ok(AudioChunk::new(samples, 16_000, 1))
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

    fn no_signal(&self) -> bool {
        self.silent.load(Ordering::SeqCst)
    }
}

struct ControllableAudio {
    silent: Arc<AtomicBool>,
    spoken: Arc<Mutex<Option<Vec<f32>>>>,
}

impl AudioSource for ControllableAudio {
    fn list_devices(&self) -> AppResult<Vec<AudioDevice>> {
        Ok(Vec::new())
    }

    fn start_capture(
        &self,
        _config: AudioCaptureConfig,
    ) -> AppResult<Box<dyn AudioCaptureSession>> {
        Ok(Box::new(ControllableSession {
            silent: Arc::clone(&self.silent),
            spoken: Arc::clone(&self.spoken),
        }))
    }
}

struct NonZeroSplitter;

impl SpeechSplitter for NonZeroSplitter {
    fn split(&self, audio: &AudioChunk) -> AppResult<Vec<AudioChunk>> {
        if audio.samples.iter().any(|sample| *sample != 0.0) {
            Ok(vec![audio.clone()])
        } else {
            Ok(Vec::new())
        }
    }

    fn finished_until(&self, _audio: &AudioChunk) -> AppResult<Option<usize>> {
        Ok(None)
    }
}

struct EchoEngine;

impl AsrEngine for EchoEngine {
    fn id(&self) -> ProviderId {
        ProviderId::new("echo")
    }

    fn capabilities(&self) -> AsrCaps {
        AsrCaps::new(vec![Language::parse("en").unwrap()], 16_000, true)
    }

    fn start(&self, _opts: AsrOptions) -> AppResult<Box<dyn AsrSession>> {
        Err(AppError::unsupported("batch only"))
    }

    fn transcribe(&self, _samples: &[f32], opts: AsrOptions) -> AppResult<Transcript> {
        let mut transcript = Transcript::new(
            TranscriptId::new("echo-1"),
            "hello after silence",
            opts.languages,
        );
        transcript.segments = vec![TranscriptSegment::new("hello after silence", 0, 100).unwrap()];
        Ok(transcript)
    }
}

struct RecordingInjector(Arc<Mutex<Vec<String>>>);

impl TextInjector for RecordingInjector {
    fn insert(&self, text: &str, method: InsertMethod) -> AppResult<InsertOutcome> {
        self.0.lock().unwrap().push(text.to_owned());
        Ok(InsertOutcome::success(method))
    }
}

fn wait_until(deadline: Instant, mut predicate: impl FnMut() -> bool, label: &str) {
    while Instant::now() < deadline {
        if predicate() {
            return;
        }
        thread::sleep(Duration::from_millis(5));
    }
    panic!("timed out waiting for {label}");
}

#[test]
fn microphone_no_signal_emits_notice_without_ending_recording_and_clears_when_user_speaks() {
    let silent = Arc::new(AtomicBool::new(false));
    let spoken = Arc::new(Mutex::new(None));
    let inserted = Arc::new(Mutex::new(Vec::new()));
    let events = Arc::new(Mutex::new(Vec::<PipelineEvent>::new()));

    let mut pipeline = DictationPipeline::new(PipelineDeps {
        audio: Arc::new(ControllableAudio {
            silent: Arc::clone(&silent),
            spoken: Arc::clone(&spoken),
        }),
        splitter: Arc::new(NonZeroSplitter),
        engine: Arc::new(EchoEngine),
        injector: Arc::new(RecordingInjector(Arc::clone(&inserted))),
        llm: None,
    });
    let events_ref = Arc::clone(&events);
    pipeline.set_listener(Arc::new(move |event| {
        events_ref.lock().unwrap().push(event.clone());
    }));

    let pipeline_config = PipelineConfig::bundled().unwrap();
    let request = DictationRequest {
        capture: AudioCaptureConfig::new(16_000, 10),
        recognition: AsrOptions::new(Languages::parse("en").unwrap()),
        insert_method: InsertMethod::CopyOnly,
        output: OutputTiming::AtTheEnd,
        pause_check_ms: 100,
        partial: pipeline_config.partial,
        continuation: pipeline_config.continuation,
        fillers: None,
        chinese_script: None,
        terms: Vec::new(),
        correction: None,
        mode: None,
        keep_audio: false,
    };
    pipeline.start(request).unwrap();
    assert_eq!(pipeline.state(), DictationState::Recording);

    silent.store(true, Ordering::SeqCst);
    wait_until(
        Instant::now() + Duration::from_secs(2),
        || {
            events
                .lock()
                .unwrap()
                .iter()
                .any(|e| matches!(e, PipelineEvent::MicrophoneNoSignal { active: true, .. }))
        },
        "MicrophoneNoSignal(true)",
    );
    thread::sleep(Duration::from_millis(30));
    assert_eq!(pipeline.state(), DictationState::Recording);
    {
        let recorded_events = events.lock().unwrap();
        assert!(
            !recorded_events
                .iter()
                .any(|e| matches!(e, PipelineEvent::RecordingEnded { .. })),
            "no-signal notice must not end recording"
        );
        let true_count = recorded_events
            .iter()
            .filter(|e| matches!(e, PipelineEvent::MicrophoneNoSignal { active: true, .. }))
            .count();
        assert_eq!(true_count, 1, "no-signal notice must fire once per edge");
    }

    *spoken.lock().unwrap() = Some(vec![0.25_f32; 160]);
    wait_until(
        Instant::now() + Duration::from_secs(2),
        || {
            events
                .lock()
                .unwrap()
                .iter()
                .any(|e| matches!(e, PipelineEvent::MicrophoneNoSignal { active: false, .. }))
        },
        "MicrophoneNoSignal(false)",
    );

    let outcome = pipeline.finish().unwrap();
    assert_eq!(
        outcome.transcript.final_text.as_deref(),
        Some("hello after silence")
    );
    assert_eq!(*inserted.lock().unwrap(), vec!["hello after silence"]);
}
