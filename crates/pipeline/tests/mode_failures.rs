mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use dictation_api::LlmEngine;
use dictation_types::{AppError, ErrorKind, LlmChunk, Mode, ModeId};
use pipeline::{DictationState, ModeRequest, ModeTuning, PipelineConfig, PipelineEvent};
use support::llm::{BlockingCompleteLlm, BlockingStreamLlm, Gate, InterruptibleLlm, RecordingLlm};
use support::{Setup, heard, request};

fn mode_request(mode: Mode) -> ModeRequest {
    ModeRequest::new(mode, PipelineConfig::bundled().unwrap().mode)
}

#[test]
fn mode_failures_return_error_without_inserting_and_preserve_cleaned_text() {
    type FailureCase = (&'static str, Option<Arc<dyn LlmEngine>>, ErrorKind);
    let failures: [FailureCase; 7] = [
        (
            "complete error",
            Some(RecordingLlm::replying(|_| {
                Err(AppError::llm("provider unavailable"))
            })),
            ErrorKind::LlmEngine,
        ),
        (
            "stream error",
            Some(RecordingLlm::replying(|_| {
                Ok(vec![
                    Ok(LlmChunk::text("Partial ")),
                    Err(AppError::network("connection reset")),
                ])
            })),
            ErrorKind::Network,
        ),
        (
            "empty reply",
            Some(RecordingLlm::replying(|_| Ok(vec![Ok(LlmChunk::text(""))]))),
            ErrorKind::LlmEngine,
        ),
        (
            "whitespace-only reply",
            Some(RecordingLlm::replying(|_| {
                Ok(vec![Ok(LlmChunk::text("  \n\t "))])
            })),
            ErrorKind::LlmEngine,
        ),
        (
            "truncated reply",
            Some(RecordingLlm::replying(|_| {
                Ok(vec![
                    Ok(LlmChunk::text("Bonjour le")),
                    Ok(LlmChunk {
                        delta: String::new(),
                        is_final: true,
                        usage: None,
                        truncated: true,
                    }),
                ])
            })),
            ErrorKind::LlmEngine,
        ),
        ("no llm engine configured", None, ErrorKind::LlmEngine),
        (
            "engine-side cancelled error",
            Some(RecordingLlm::replying(|_| {
                Err(AppError::cancelled("upstream cancelled"))
            })),
            ErrorKind::LlmEngine,
        ),
    ];

    for (label, llm, expected_kind) in failures {
        let mut setup = Setup::saying(vec![heard("Uh, hello world", "en")]);
        setup.llm = llm;
        let (mut pipeline, log) = setup.build();

        let mut req = request("en", true);
        req.mode = Some(mode_request(Mode::with_llm(
            ModeId::new("translate"),
            "Translate",
            "Translate: {text}",
        )));
        pipeline.start(req).unwrap();
        let err = pipeline
            .finish()
            .expect_err(&format!("{label} must fail dictation"));

        assert_eq!(err.kind, expected_kind, "{label}: {err}");
        assert_eq!(pipeline.state(), DictationState::Idle, "{label}");
        let log = log.lock().unwrap();
        assert!(log.inserted.is_empty(), "{label} must not insert raw text");
        assert!(
            matches!(
                log.events.last(),
                Some(PipelineEvent::Failed { error, text, .. })
                    if error.kind == expected_kind && text.as_deref() == Some("Hello world")
            ),
            "{label}: {:?}",
            log.events.last()
        );
    }
}

#[test]
fn mode_timeout_fails_without_inserting_and_stops_streaming() {
    let gate = Arc::new(Gate::default());
    let mut setup = Setup::saying(vec![heard("Uh, translate this", "en")]);
    setup.llm = Some(Arc::new(BlockingCompleteLlm {
        gate: Arc::clone(&gate),
    }));
    let (mut pipeline, log) = setup.build();

    let mut req = request("en", true);
    req.mode = Some(ModeRequest::new(
        Mode::with_llm(ModeId::new("translate"), "Translate", "Translate: {text}"),
        ModeTuning {
            timeout_ms: 40,
            stream_idle_timeout_ms: 40,
            stream_max_duration_ms: 80,
            max_chunk_chars: 220,
        },
    ));
    pipeline.start(req).unwrap();
    let started = Instant::now();
    let err = pipeline.finish().unwrap_err();
    assert!(started.elapsed() < Duration::from_secs(2));
    assert_eq!(err.kind, ErrorKind::Timeout);
    assert_eq!(pipeline.state(), DictationState::Idle);
    {
        let log = log.lock().unwrap();
        assert!(log.inserted.is_empty());
        assert!(matches!(
            log.events.last(),
            Some(PipelineEvent::Failed { error, text, .. })
                if error.kind == ErrorKind::Timeout && text.as_deref() == Some("Translate this")
        ));
    }
    gate.release();
    gate.wait_exited();

    let gate = Arc::new(Gate::default());
    let chunks_pulled = Arc::new(AtomicUsize::new(0));
    let stream_dropped = Arc::new(AtomicBool::new(false));
    let mut setup = Setup::saying(vec![heard("Translate this", "en")]);
    setup.llm = Some(Arc::new(BlockingStreamLlm {
        gate: Arc::clone(&gate),
        chunks_pulled: Arc::clone(&chunks_pulled),
        stream_dropped: Arc::clone(&stream_dropped),
        calls: AtomicUsize::new(0),
        second_reply: None,
    }));
    let (mut pipeline, log) = setup.build();

    let mut req = request("en", true);
    req.mode = Some(ModeRequest::new(
        Mode::with_llm(ModeId::new("translate"), "Translate", "Translate: {text}"),
        ModeTuning {
            timeout_ms: 40,
            stream_idle_timeout_ms: 40,
            stream_max_duration_ms: 80,
            max_chunk_chars: 220,
        },
    ));
    pipeline.start(req).unwrap();
    let err = pipeline.finish().unwrap_err();
    assert_eq!(err.kind, ErrorKind::Timeout);
    assert!(log.lock().unwrap().inserted.is_empty());
    gate.release();
    gate.wait_exited();
    assert!(stream_dropped.load(Ordering::SeqCst));
    assert_eq!(chunks_pulled.load(Ordering::SeqCst), 2);
}

#[test]
fn cancelling_mode_step_interrupts_llm_and_inserts_nothing() {
    for block_in_complete in [true, false] {
        let gate = Arc::new(Gate::default());
        let interrupt_calls = Arc::new(AtomicUsize::new(0));
        let llm = Arc::new(InterruptibleLlm {
            gate: Arc::clone(&gate),
            interrupt_calls: Arc::clone(&interrupt_calls),
            block_in_complete,
        });
        let mut setup = Setup::saying(vec![heard("Translate this", "en")]);
        setup.llm = Some(llm);
        let (mut pipeline, log) = setup.build();
        let cancel = pipeline.cancel_handle();

        let mut req = request("en", true);
        req.mode = Some(mode_request(Mode::with_llm(
            ModeId::new("translate"),
            "Translate",
            "Translate: {text}",
        )));
        pipeline.start(req).unwrap();

        let cancel_gate = Arc::clone(&gate);
        let canceller = thread::spawn(move || {
            cancel_gate.wait_entered();
            cancel.cancel();
        });

        let started = Instant::now();
        let err = pipeline.finish().unwrap_err();
        canceller.join().unwrap();

        gate.wait_exited();
        assert!(started.elapsed() < Duration::from_secs(2));
        assert_eq!(err.kind, ErrorKind::Cancelled);
        assert_eq!(interrupt_calls.load(Ordering::SeqCst), 1);
        assert_eq!(pipeline.state(), DictationState::Idle);
        let log = log.lock().unwrap();
        assert!(log.inserted.is_empty());
        assert!(matches!(
            log.events.last(),
            Some(PipelineEvent::Cancelled { .. })
        ));
    }

    let gate = Arc::new(Gate::default());
    let chunks_pulled = Arc::new(AtomicUsize::new(0));
    let stream_dropped = Arc::new(AtomicBool::new(false));
    let mut setup = Setup::saying(vec![heard("First", "en"), heard("Second", "en")]);
    setup.heard = Some(vec![vec![0.5; 16]]);
    setup.llm = Some(Arc::new(BlockingStreamLlm {
        gate: Arc::clone(&gate),
        chunks_pulled: Arc::clone(&chunks_pulled),
        stream_dropped: Arc::clone(&stream_dropped),
        calls: AtomicUsize::new(0),
        second_reply: Some("Deuxième".to_owned()),
    }));
    let (mut pipeline, log) = setup.build();
    let cancel = pipeline.cancel_handle();

    let mut req = request("en", true);
    req.mode = Some(mode_request(Mode::with_llm(
        ModeId::new("translate"),
        "Translate",
        "Translate: {text}",
    )));
    pipeline.start(req.clone()).unwrap();
    let cancel_gate = Arc::clone(&gate);
    let canceller = thread::spawn(move || {
        cancel_gate.wait_entered();
        cancel.cancel();
    });
    assert_eq!(pipeline.finish().unwrap_err().kind, ErrorKind::Cancelled);
    canceller.join().unwrap();
    gate.release();
    gate.wait_exited();
    assert!(stream_dropped.load(Ordering::SeqCst));
    assert_eq!(chunks_pulled.load(Ordering::SeqCst), 2);

    pipeline.start(req).unwrap();
    let outcome = pipeline.finish().unwrap();
    assert!(outcome.mode_applied);
    assert_eq!(outcome.transcript.final_text.as_deref(), Some("Deuxième"));
    assert_eq!(log.lock().unwrap().inserted[0].0, "Deuxième");
}
