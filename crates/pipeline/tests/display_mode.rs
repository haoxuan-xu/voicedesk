mod support;

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

use dictation_api::{BoxStream, LlmEngine};
use dictation_types::{
    AppError, AppResult, ErrorKind, LlmCaps, LlmChunk, LlmRequest, Mode, ModeId, ModeOutput,
    ModelId, ProviderId, TokenUsage,
};
use pipeline::{ModeRequest, ModeTuning, PipelineConfig, PipelineEvent};
use support::llm::RecordingLlm;
use support::{Setup, heard, request};

fn bundled_config() -> PipelineConfig {
    PipelineConfig::bundled().unwrap()
}

fn ask_mode() -> Mode {
    Mode::with_llm(
        ModeId::new("ask"),
        "Ask",
        "Answer the user's question concisely.",
    )
    .with_output(ModeOutput::DisplayOnly)
}

#[test]
fn display_only_mode_streams_events_without_inserting_text() {
    let usage = TokenUsage::new(15, 22);
    let llm = RecordingLlm::replying(move |_| {
        Ok(vec![
            Ok(LlmChunk::text("First part. ")),
            Ok(LlmChunk::text("Second part.")),
            Ok(LlmChunk {
                delta: String::new(),
                is_final: true,
                usage: Some(usage),
                truncated: false,
            }),
        ])
    });
    let mut setup = Setup::saying(vec![heard("Uh, what is the capital of France", "en")]);
    setup.llm = Some(Arc::clone(&llm) as Arc<dyn LlmEngine>);
    let (mut pipeline, log) = setup.build();

    let mut mode_req = ModeRequest::new(ask_mode(), bundled_config().mode);
    mode_req.model_id = Some(ModelId::new("ask-v1"));
    let mut req = request("en", true);
    req.mode = Some(mode_req);

    pipeline.start(req).unwrap();
    let outcome = pipeline.finish().unwrap();

    assert!(outcome.mode_applied);
    assert!(!outcome.corrected);
    assert!(!outcome.truncated);
    assert_eq!(outcome.mode_id, Some(ModeId::new("ask")));
    assert_eq!(outcome.insert, None);
    assert_eq!(outcome.transcript.raw_text, "What is the capital of France");
    assert_eq!(
        outcome.transcript.final_text.as_deref(),
        Some("First part. Second part.")
    );
    assert_eq!(outcome.transcript.token_usage, Some(usage));

    let log = log.lock().unwrap();
    assert!(log.inserted.is_empty(), "display-only mode must not insert");
    assert!(log.copied.is_empty(), "display-only mode must not copy");

    let input_ready_index = log
        .events
        .iter()
        .position(|event| {
            matches!(
                event,
                PipelineEvent::ModeInputReady { mode, text, .. }
                    if mode.as_str() == "ask" && text == "What is the capital of France"
            )
        })
        .expect("ModeInputReady must be emitted");
    let deltas: Vec<&str> = log
        .events
        .iter()
        .skip(input_ready_index + 1)
        .filter_map(|event| match event {
            PipelineEvent::ModeOutputDelta { mode, delta, .. } if mode.as_str() == "ask" => {
                Some(delta.as_str())
            }
            _ => None,
        })
        .collect();
    assert_eq!(deltas, vec!["First part. ", "Second part."]);
    assert!(
        log.events
            .iter()
            .all(|event| !matches!(event, PipelineEvent::LlmProcessing { .. })),
        "display-only mode hands off to the ask card instead of emitting LlmProcessing"
    );
    assert!(matches!(
        log.events.last(),
        Some(PipelineEvent::Completed { outcome })
            if outcome.insert.is_none() && outcome.mode_id == Some(ModeId::new("ask"))
    ));

    let calls = llm.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].stream, Some(true));
}

#[test]
fn display_only_mode_preserves_truncated_reply_while_insert_mode_rejects_it() {
    let truncated_chunks = || {
        Ok(vec![
            Ok(LlmChunk::text("Partial answer that hit the limit")),
            Ok(LlmChunk {
                delta: String::new(),
                is_final: true,
                usage: None,
                truncated: true,
            }),
        ])
    };

    let mut ask_setup = Setup::saying(vec![heard("Explain everything", "en")]);
    ask_setup.llm = Some(RecordingLlm::replying(move |_| truncated_chunks()));
    let (mut ask_pipeline, ask_log) = ask_setup.build();
    let mut ask_req = request("en", true);
    ask_req.mode = Some(ModeRequest::new(ask_mode(), bundled_config().mode));
    ask_pipeline.start(ask_req).unwrap();
    let ask_outcome = ask_pipeline.finish().unwrap();
    assert!(ask_outcome.truncated);
    assert_eq!(
        ask_outcome.transcript.final_text.as_deref(),
        Some("Partial answer that hit the limit")
    );
    assert!(ask_log.lock().unwrap().inserted.is_empty());

    let mut translate_setup = Setup::saying(vec![heard("Translate everything", "en")]);
    translate_setup.llm = Some(RecordingLlm::replying(move |_| truncated_chunks()));
    let (mut translate_pipeline, translate_log) = translate_setup.build();
    let mut translate_req = request("en", true);
    translate_req.mode = Some(ModeRequest::new(
        Mode::with_llm(ModeId::new("translate"), "Translate", "Translate: {text}"),
        bundled_config().mode,
    ));
    translate_pipeline.start(translate_req).unwrap();
    let err = translate_pipeline.finish().unwrap_err();
    assert_eq!(err.kind, ErrorKind::LlmEngine);
    assert!(translate_log.lock().unwrap().inserted.is_empty());
}

#[test]
fn display_only_mode_with_empty_speech_skips_llm_and_input_ready_event() {
    let llm = RecordingLlm::replying(|_| Ok(vec![Ok(LlmChunk::text("Should not run"))]));
    let mut setup = Setup::saying(vec![heard("uh", "en")]);
    setup.llm = Some(Arc::clone(&llm) as Arc<dyn LlmEngine>);
    let (mut pipeline, log) = setup.build();

    let mut req = request("en", true);
    req.mode = Some(ModeRequest::new(ask_mode(), bundled_config().mode));
    pipeline.start(req).unwrap();
    let outcome = pipeline.finish().unwrap();

    assert!(!outcome.mode_applied);
    assert_eq!(outcome.insert, None);
    assert_eq!(outcome.transcript.final_text.as_deref(), Some(""));
    assert!(llm.calls().is_empty());
    let log = log.lock().unwrap();
    assert!(log.inserted.is_empty());
    assert!(
        !log.events
            .iter()
            .any(|event| matches!(event, PipelineEvent::ModeInputReady { .. }))
    );
}

#[test]
fn display_only_mode_failure_reports_mode_id_and_preserves_cleaned_question() {
    let llm = RecordingLlm::replying(|_| Err(AppError::network("connection reset")));
    let mut setup = Setup::saying(vec![heard("Uh, how far is the moon", "en")]);
    setup.llm = Some(Arc::clone(&llm) as Arc<dyn LlmEngine>);
    let (mut pipeline, log) = setup.build();

    let mut req = request("en", true);
    req.mode = Some(ModeRequest::new(ask_mode(), bundled_config().mode));
    pipeline.start(req).unwrap();
    let err = pipeline.finish().unwrap_err();
    assert_eq!(err.kind, ErrorKind::Network);

    let log = log.lock().unwrap();
    assert!(log.inserted.is_empty());
    assert!(matches!(
        log.events.last(),
        Some(PipelineEvent::Failed {
            error,
            mode_id,
            text,
            transcript,
            ..
        }) if error.kind == ErrorKind::Network
            && *mode_id == Some(ModeId::new("ask"))
            && text.as_deref() == Some("How far is the moon")
            && transcript.as_ref().map(|t| t.raw_text.as_str()) == Some("How far is the moon")
    ));
}

struct PacedStreamLlm {
    delays_ms: Vec<u64>,
    interrupts: Arc<AtomicUsize>,
}

impl LlmEngine for PacedStreamLlm {
    fn id(&self) -> ProviderId {
        ProviderId::new("paced-llm")
    }

    fn capabilities(&self) -> LlmCaps {
        LlmCaps::new(true, true)
    }

    fn interrupt(&self) {
        self.interrupts.fetch_add(1, Ordering::SeqCst);
    }

    fn complete(&self, _req: LlmRequest) -> AppResult<BoxStream<'_, AppResult<LlmChunk>>> {
        let delays = self.delays_ms.clone();
        Ok(Box::new(delays.into_iter().enumerate().map(
            |(index, delay)| {
                thread::sleep(Duration::from_millis(delay));
                Ok(LlmChunk::text(format!("c{index} ")))
            },
        )))
    }
}

#[test]
fn display_only_stream_refreshes_idle_deadline_and_times_out_on_stall() {
    let interrupts = Arc::new(AtomicUsize::new(0));
    let mut setup = Setup::saying(vec![heard("Stream a reply", "en")]);
    setup.llm = Some(Arc::new(PacedStreamLlm {
        delays_ms: vec![25, 25, 25],
        interrupts: Arc::clone(&interrupts),
    }));
    let (mut pipeline, _log) = setup.build();

    let mut req = request("en", true);
    req.mode = Some(ModeRequest::new(
        ask_mode(),
        ModeTuning {
            timeout_ms: 35,
            stream_idle_timeout_ms: 120,
            stream_max_duration_ms: 500,
            max_chunk_chars: 220,
        },
    ));
    pipeline.start(req).unwrap();
    let outcome = pipeline.finish().unwrap();
    assert_eq!(outcome.transcript.final_text.as_deref(), Some("c0 c1 c2"));
    assert_eq!(interrupts.load(Ordering::SeqCst), 0);

    let stall_interrupts = Arc::new(AtomicUsize::new(0));
    let mut stall_setup = Setup::saying(vec![heard("Stall reply", "en")]);
    stall_setup.llm = Some(Arc::new(PacedStreamLlm {
        delays_ms: vec![10, 200],
        interrupts: Arc::clone(&stall_interrupts),
    }));
    let (mut stall_pipeline, _log) = stall_setup.build();

    let mut stall_req = request("en", true);
    stall_req.mode = Some(ModeRequest::new(
        ask_mode(),
        ModeTuning {
            timeout_ms: 35,
            stream_idle_timeout_ms: 40,
            stream_max_duration_ms: 500,
            max_chunk_chars: 220,
        },
    ));
    stall_pipeline.start(stall_req).unwrap();
    let err = stall_pipeline.finish().unwrap_err();
    assert_eq!(err.kind, ErrorKind::Timeout);
    assert!(stall_interrupts.load(Ordering::SeqCst) >= 1);
}

struct BlockingCancelLlm {
    started: Arc<(Mutex<bool>, Condvar)>,
    released: Arc<(Mutex<bool>, Condvar)>,
    interrupted: Arc<AtomicBool>,
}

impl LlmEngine for BlockingCancelLlm {
    fn id(&self) -> ProviderId {
        ProviderId::new("blocking-cancel-llm")
    }

    fn capabilities(&self) -> LlmCaps {
        LlmCaps::new(true, true)
    }

    fn interrupt(&self) {
        self.interrupted.store(true, Ordering::SeqCst);
        let (lock, wake) = &*self.released;
        *lock.lock().unwrap() = true;
        wake.notify_all();
    }

    fn complete(&self, _req: LlmRequest) -> AppResult<BoxStream<'_, AppResult<LlmChunk>>> {
        let started = Arc::clone(&self.started);
        let released = Arc::clone(&self.released);
        let mut step = 0usize;
        Ok(Box::new(std::iter::from_fn(move || {
            step += 1;
            if step == 1 {
                let (lock, wake) = &*started;
                *lock.lock().unwrap() = true;
                wake.notify_all();
                return Some(Ok(LlmChunk::text("Start ")));
            }
            let (lock, wake) = &*released;
            let mut guard = lock.lock().unwrap();
            while !*guard {
                guard = wake.wait(guard).unwrap();
            }
            None
        })))
    }
}

#[test]
fn cancelling_display_only_mode_mid_stream_interrupts_llm_and_emits_cancelled() {
    let started = Arc::new((Mutex::new(false), Condvar::new()));
    let released = Arc::new((Mutex::new(false), Condvar::new()));
    let interrupted = Arc::new(AtomicBool::new(false));
    let mut setup = Setup::saying(vec![heard("Cancel mid answer", "en")]);
    setup.llm = Some(Arc::new(BlockingCancelLlm {
        started: Arc::clone(&started),
        released: Arc::clone(&released),
        interrupted: Arc::clone(&interrupted),
    }));
    let (mut pipeline, log) = setup.build();
    let cancel = pipeline.cancel_handle();

    let mut req = request("en", true);
    req.mode = Some(ModeRequest::new(ask_mode(), bundled_config().mode));
    pipeline.start(req).unwrap();

    let waiter = thread::spawn(move || {
        let (lock, wake) = &*started;
        let mut guard = lock.lock().unwrap();
        while !*guard {
            guard = wake.wait(guard).unwrap();
        }
        cancel.cancel();
    });

    let err = pipeline.finish().unwrap_err();
    waiter.join().unwrap();
    assert_eq!(err.kind, ErrorKind::Cancelled);
    assert!(interrupted.load(Ordering::SeqCst));
    let log = log.lock().unwrap();
    assert!(matches!(
        log.events.last(),
        Some(PipelineEvent::Cancelled { .. })
    ));
}
