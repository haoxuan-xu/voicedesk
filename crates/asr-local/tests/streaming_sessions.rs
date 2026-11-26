mod support;

use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use asr_local::{
    BackendSpec, LocalAsrEngine, ModelBackend, PartialSpeech, RecognitionTuning, SpeechModel,
    StreamingSpeechSession,
};
use dictation_api::fakes::{FakeClock, FakeModelStore};
use dictation_api::{AsrEngine, ModelStore};
use dictation_types::{
    AppError, AppResult, AsrOptions, CancelToken, ErrorKind, ModelDescriptor, ProviderId,
};
use support::{ENGINE, options, ramp, speech_entry, tuning};

struct StreamCall {
    sample_rate_hz: u32,
    opts: AsrOptions,
    partial_min_interval_ms: u64,
}

#[derive(Default)]
struct StreamState {
    loads: AtomicUsize,
    recognise_calls: AtomicUsize,
    start_calls: Mutex<Vec<StreamCall>>,
    pushed: Mutex<Vec<Vec<f32>>>,
    push_replies: Mutex<VecDeque<AppResult<Option<PartialSpeech>>>>,
    finish_replies: Mutex<VecDeque<AppResult<Vec<String>>>>,
    /// `(error, mark_unusable, stopped_by_cancel)`
    start_errors: Mutex<VecDeque<(AppError, bool, bool)>>,
    cancel_calls: AtomicUsize,
    allow_streaming_session: AtomicBool,
}

#[derive(Clone)]
struct StreamingBackend {
    state: Arc<StreamState>,
    clock: FakeClock,
}

impl StreamingBackend {
    fn new(clock: FakeClock) -> Self {
        let state = StreamState::default();
        state.allow_streaming_session.store(true, Ordering::SeqCst);
        Self {
            state: Arc::new(state),
            clock,
        }
    }
}

impl BackendSpec for StreamingBackend {
    fn engine_id(&self) -> ProviderId {
        ProviderId::new(ENGINE)
    }

    fn check(&self, _model: &ModelDescriptor) -> AppResult<()> {
        Ok(())
    }
}

impl ModelBackend for StreamingBackend {
    fn load(
        &self,
        _model: &ModelDescriptor,
        _dir: &Path,
        _tuning: &RecognitionTuning,
        _cancel: &CancelToken,
    ) -> AppResult<Box<dyn SpeechModel>> {
        self.state.loads.fetch_add(1, Ordering::SeqCst);
        self.clock.advance_ms(25);
        Ok(Box::new(StreamingModel {
            state: Arc::clone(&self.state),
            clock: self.clock.clone(),
            usable: Arc::new(AtomicBool::new(true)),
            stopped_by_cancel: Arc::new(AtomicBool::new(false)),
        }))
    }
}

struct StreamingModel {
    state: Arc<StreamState>,
    clock: FakeClock,
    usable: Arc<AtomicBool>,
    stopped_by_cancel: Arc<AtomicBool>,
}

impl SpeechModel for StreamingModel {
    fn recognise(
        &self,
        _samples: &[f32],
        _sample_rate_hz: u32,
        _opts: &AsrOptions,
        _cancel: &CancelToken,
    ) -> AppResult<String> {
        self.state.recognise_calls.fetch_add(1, Ordering::SeqCst);
        Ok("batch result".to_owned())
    }

    fn start_session(
        &self,
        sample_rate_hz: u32,
        opts: &AsrOptions,
        partial_min_interval_ms: u64,
        cancel: &CancelToken,
    ) -> AppResult<Box<dyn StreamingSpeechSession>> {
        if !self.state.allow_streaming_session.load(Ordering::SeqCst) {
            return Err(AppError::unsupported("streaming not implemented"));
        }
        self.state.start_calls.lock().unwrap().push(StreamCall {
            sample_rate_hz,
            opts: opts.clone(),
            partial_min_interval_ms,
        });
        if let Some((err, mark_unusable, by_cancel)) =
            self.state.start_errors.lock().unwrap().pop_front()
        {
            if by_cancel {
                self.stopped_by_cancel.store(true, Ordering::SeqCst);
            }
            if mark_unusable {
                self.usable.store(false, Ordering::SeqCst);
            }
            return Err(err);
        }
        let usable = Arc::clone(&self.usable);
        let stopped_by_cancel = Arc::clone(&self.stopped_by_cancel);
        let _watch = cancel.on_cancel(move || {
            stopped_by_cancel.store(true, Ordering::SeqCst);
            usable.store(false, Ordering::SeqCst);
        });
        Ok(Box::new(FakeStreamSession {
            state: Arc::clone(&self.state),
            clock: self.clock.clone(),
            latest: None,
            cancel: cancel.clone(),
        }))
    }

    fn is_usable(&self) -> bool {
        self.usable.load(Ordering::SeqCst)
    }

    fn stopped_by_cancel(&self) -> bool {
        self.stopped_by_cancel.load(Ordering::SeqCst)
    }
}

struct FakeStreamSession {
    state: Arc<StreamState>,
    clock: FakeClock,
    latest: Option<PartialSpeech>,
    cancel: CancelToken,
}

impl StreamingSpeechSession for FakeStreamSession {
    fn push_audio(&mut self, samples: &[f32]) -> AppResult<Option<PartialSpeech>> {
        if self.cancel.is_cancelled() {
            return Err(AppError::cancelled("stopped"));
        }
        self.state.pushed.lock().unwrap().push(samples.to_vec());
        self.clock.advance_ms(10);
        match self.state.push_replies.lock().unwrap().pop_front() {
            Some(Ok(Some(partial))) => {
                self.latest = Some(partial.clone());
                Ok(Some(partial))
            }
            Some(Ok(None)) => Ok(None),
            Some(Err(err)) => Err(err),
            None => Ok(None),
        }
    }

    fn partial(&self) -> AppResult<Option<PartialSpeech>> {
        if self.cancel.is_cancelled() {
            return Err(AppError::cancelled("stopped"));
        }
        Ok(self.latest.clone())
    }

    fn finish(&mut self) -> AppResult<Vec<String>> {
        if self.cancel.is_cancelled() {
            return Err(AppError::cancelled("stopped"));
        }
        self.clock.advance_ms(15);
        self.state
            .finish_replies
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| Ok(Vec::new()))
    }

    fn cancel(&mut self) -> AppResult<()> {
        self.state.cancel_calls.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

fn streaming_model(max_audio_secs: Option<&str>) -> ModelDescriptor {
    let mut settings = vec![
        ("sampleRateHz", "16000"),
        ("languageMixing", "one"),
        ("supportsStreaming", "true"),
    ];
    if let Some(secs) = max_audio_secs {
        settings.push(("maxAudioSecs", secs));
    }
    speech_entry("stream-model", ENGINE, &["en", "zh"], &settings)
}

fn build_engine(
    model: ModelDescriptor,
    partial_min_interval_ms: u64,
) -> (LocalAsrEngine, StreamingBackend, FakeClock) {
    let clock = FakeClock::new(1_000_000);
    let backend = StreamingBackend::new(clock.clone());
    let store = FakeModelStore::new(vec![model.clone()]);
    store
        .import_local(&model.id, Path::new("installed/stream-model"))
        .unwrap();
    let mut t = tuning();
    t.partial_min_interval_ms = partial_min_interval_ms;
    let engine = LocalAsrEngine::new(
        Arc::new(backend.clone()),
        Arc::new(store),
        Arc::new(clock.clone()),
        model,
        t,
    )
    .unwrap();
    (engine, backend, clock)
}

fn streaming_opts(spec: &str) -> AsrOptions {
    let mut opts = options(spec);
    opts.streaming = true;
    opts
}

#[test]
fn streaming_session_converts_partials_and_final_segments_to_transcripts() {
    let (engine, backend, _) = build_engine(streaming_model(None), 120);
    backend.state.push_replies.lock().unwrap().extend([
        Ok(Some(PartialSpeech {
            stable_segments: Vec::new(),
            pending: "  hel  ".to_owned(),
        })),
        Ok(None),
        Ok(Some(PartialSpeech {
            stable_segments: vec!["First sentence.".to_owned(), "  ".to_owned()],
            pending: " second dra ".to_owned(),
        })),
    ]);
    backend
        .state
        .finish_replies
        .lock()
        .unwrap()
        .push_back(Ok(vec![
            "First sentence.".to_owned(),
            " Second final. ".to_owned(),
        ]));

    let mut session = engine.start(streaming_opts("en")).unwrap();
    assert_eq!(engine.unload().unwrap_err().kind, ErrorKind::AlreadyExists);

    let start_calls = backend.state.start_calls.lock().unwrap();
    assert_eq!(start_calls.len(), 1);
    assert_eq!(start_calls[0].sample_rate_hz, 16_000);
    assert_eq!(start_calls[0].opts, streaming_opts("en"));
    assert_eq!(start_calls[0].partial_min_interval_ms, 120);
    drop(start_calls);

    let p1 = session
        .push_audio(&ramp(1_600))
        .unwrap()
        .expect("partial 1");
    assert!(p1.is_partial);
    assert_eq!(p1.raw_text, "hel");
    assert_eq!(p1.audio_duration_ms, 100);
    assert_eq!(p1.segments.len(), 1);
    assert_eq!(p1.segments[0].text, "hel");
    assert!(!p1.segments[0].is_final);
    assert_eq!(p1.timings.get("model_load"), Some(25));
    assert_eq!(p1.request_routes.len(), 1);
    assert!(p1.request_routes[0].is_local());

    assert_eq!(session.push_audio(&ramp(1_600)).unwrap(), None);
    let cached = session.partial_transcript().unwrap().expect("cached");
    assert!(cached.is_partial);
    assert_eq!(cached.raw_text, "hel");
    assert_eq!(cached.audio_duration_ms, 200);

    let p2 = session
        .push_audio(&ramp(3_200))
        .unwrap()
        .expect("partial 2");
    assert!(p2.is_partial);
    assert_eq!(p2.raw_text, "First sentence. second dra");
    assert_eq!(p2.audio_duration_ms, 400);
    assert_eq!(p2.segments.len(), 2);
    assert_eq!(p2.segments[0].text, "First sentence.");
    assert!(p2.segments[0].is_final);
    assert_eq!(p2.segments[1].text, "second dra");
    assert!(!p2.segments[1].is_final);

    let final_t = session.finish().unwrap();
    assert!(!final_t.is_partial);
    assert_eq!(final_t.id, p1.id);
    assert_eq!(final_t.raw_text, "First sentence. Second final.");
    assert_eq!(final_t.audio_duration_ms, 400);
    assert_eq!(final_t.segments.len(), 2);
    assert!(final_t.segments.iter().all(|s| s.is_final));
    assert_eq!(final_t.segments[0].text, "First sentence.");
    assert_eq!(final_t.segments[1].text, "Second final.");

    assert_eq!(session.partial_transcript().unwrap(), None);
    assert!(session.push_audio(&ramp(160)).is_err());
    assert!(session.finish().is_err());
    assert!(engine.unload().unwrap());
}

#[test]
fn non_streaming_options_on_streaming_capable_model_still_use_batch_recognise() {
    let (engine, backend, _) = build_engine(streaming_model(None), 100);
    let transcript = engine.transcribe(&ramp(1_600), options("en")).unwrap();
    assert_eq!(transcript.raw_text, "batch result");
    assert_eq!(backend.state.recognise_calls.load(Ordering::SeqCst), 1);
    assert!(backend.state.start_calls.lock().unwrap().is_empty());
}

#[test]
fn streaming_session_cancel_interrupt_reload_and_error_cleanup() {
    let (engine, backend, _) = build_engine(streaming_model(Some("1")), 50);
    let mut session = engine.start(streaming_opts("en")).unwrap();
    session.push_audio(&ramp(8_000)).unwrap();
    assert_eq!(
        session.push_audio(&ramp(8_001)).unwrap_err().kind,
        ErrorKind::Validation
    );
    session.cancel().unwrap();
    session.cancel().unwrap();
    assert_eq!(backend.state.cancel_calls.load(Ordering::SeqCst), 1);
    assert!(session.push_audio(&ramp(100)).is_err());
    assert!(engine.unload().unwrap());

    let mut session = engine.start(streaming_opts("en")).unwrap();
    session.push_audio(&ramp(1_600)).unwrap();
    engine.interrupt();
    assert_eq!(
        session.partial_transcript().unwrap_err().kind,
        ErrorKind::Cancelled
    );
    assert_eq!(
        session.push_audio(&ramp(160)).unwrap_err().kind,
        ErrorKind::Cancelled
    );
    assert_eq!(session.finish().unwrap_err().kind, ErrorKind::Cancelled);
    drop(session);

    let mut session = engine.start(streaming_opts("en")).unwrap();
    session.cancel().unwrap();
    backend.state.start_errors.lock().unwrap().push_back((
        AppError::asr("worker killed by cancel"),
        true,
        true,
    ));
    let loads_before = backend.state.loads.load(Ordering::SeqCst);
    let mut session = engine.start(streaming_opts("en")).unwrap();
    assert_eq!(backend.state.loads.load(Ordering::SeqCst), loads_before + 1);
    session.cancel().unwrap();

    backend.state.start_errors.lock().unwrap().push_back((
        AppError::asr("worker crashed").with_retryable(true),
        true,
        false,
    ));
    let loads_before_crash = backend.state.loads.load(Ordering::SeqCst);
    let crash_err = engine
        .start(streaming_opts("en"))
        .err()
        .expect("real crash during start_session must fail without reload");
    assert_eq!(crash_err.kind, ErrorKind::AsrEngine, "{crash_err}");
    assert!(crash_err.retryable, "{crash_err}");
    assert_eq!(
        backend.state.loads.load(Ordering::SeqCst),
        loads_before_crash,
        "real start_session crash must not reload"
    );
    assert!(!engine.is_loaded());

    backend
        .state
        .push_replies
        .lock()
        .unwrap()
        .push_back(Err(AppError::asr("stream broken")));
    let mut session = engine.start(streaming_opts("en")).unwrap();
    assert_eq!(
        session.push_audio(&ramp(1_600)).unwrap_err().kind,
        ErrorKind::AsrEngine
    );
    assert!(engine.unload().unwrap());

    backend
        .state
        .allow_streaming_session
        .store(false, Ordering::SeqCst);
    let err = engine
        .start(streaming_opts("en"))
        .err()
        .expect("unsupported");
    assert_eq!(err.kind, ErrorKind::Unsupported);
    assert!(engine.unload().unwrap());
}
