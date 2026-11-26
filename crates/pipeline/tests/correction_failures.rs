mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use dictation_api::LlmEngine;
use dictation_api::fakes::FakeLlmEngine;
use dictation_types::{AppError, ErrorKind, LlmCaps, LlmChunk, ProviderId};
use pipeline::{CorrectionRequest, DictationState, PipelineEvent};
use support::llm::{
    BlockingCompleteLlm, BlockingStreamLlm, Gate, InterruptibleLlm, RecordingLlm,
    bundled_correction_tuning as bundled_tuning, correction_request,
};
use support::{Setup, heard, request};

#[test]
fn timeout_during_llm_call_or_stream_falls_back_to_cleaned_text() {
    let gate = Arc::new(Gate::default());
    let mut setup = Setup::saying(vec![heard("Uh, we meet at three", "en")]);
    setup.llm = Some(Arc::new(BlockingCompleteLlm {
        gate: Arc::clone(&gate),
    }));
    let (mut pipeline, log) = setup.build();

    let mut tuning = bundled_tuning();
    tuning.timeout_ms = 40;
    let mut req = request("en", true);
    req.correction = Some(CorrectionRequest::new("Fix typos.", tuning.clone()));

    pipeline.start(req).unwrap();
    let started = Instant::now();
    let outcome = pipeline.finish().unwrap();
    assert!(started.elapsed() < Duration::from_secs(2));
    assert!(!outcome.corrected);
    assert_eq!(
        outcome.transcript.final_text.as_deref(),
        Some("We meet at three")
    );
    assert_eq!(log.lock().unwrap().inserted[0].0, "We meet at three");
    gate.release();
    gate.wait_exited();

    let gate = Arc::new(Gate::default());
    let chunks_pulled = Arc::new(AtomicUsize::new(0));
    let stream_dropped = Arc::new(AtomicBool::new(false));
    let mut setup = Setup::saying(vec![heard("We meet at three", "en")]);
    setup.llm = Some(Arc::new(BlockingStreamLlm {
        gate: Arc::clone(&gate),
        chunks_pulled: Arc::clone(&chunks_pulled),
        stream_dropped: Arc::clone(&stream_dropped),
        calls: AtomicUsize::new(0),
        second_reply: None,
    }));
    let (mut pipeline, log) = setup.build();

    let mut req = request("en", true);
    req.correction = Some(CorrectionRequest::new("Fix typos.", tuning));
    pipeline.start(req).unwrap();
    let started = Instant::now();
    let outcome = pipeline.finish().unwrap();
    assert!(started.elapsed() < Duration::from_secs(2));
    assert!(!outcome.corrected);
    assert_eq!(
        outcome.transcript.final_text.as_deref(),
        Some("We meet at three")
    );
    assert_eq!(log.lock().unwrap().inserted[0].0, "We meet at three");

    gate.release();
    gate.wait_exited();
    assert!(stream_dropped.load(Ordering::SeqCst));
    assert_eq!(
        chunks_pulled.load(Ordering::SeqCst),
        2,
        "chunk 3 must never be pulled after timeout"
    );
}

#[test]
fn excessive_edits_and_empty_replies_are_discarded() {
    let cases = [
        (
            "zh",
            "我们下午三点开会",
            "好的，请问您希望我帮您安排下午三点的会议日程吗？",
            0.4,
            false,
            "我们下午三点开会",
        ),
        (
            "en",
            "We meet at three",
            "Let us get together sometime this afternoon around 3 PM.",
            0.4,
            false,
            "We meet at three",
        ),
        ("en", "abcd", "abxy", 0.5, true, "abxy"),
        ("en", "abcd", "abxy", 0.49, false, "abcd"),
        ("en", "We meet at three", "", 1.0, false, "We meet at three"),
        (
            "en",
            "We meet at three",
            "   \n\t ",
            1.0,
            false,
            "We meet at three",
        ),
    ];

    for (lang, spoken, reply, max_ratio, expected_corrected, expected_text) in cases {
        let fake_llm = Arc::new(FakeLlmEngine::new(
            ProviderId::new("fake-llm"),
            LlmCaps::new(true, true),
            vec![reply.to_owned()],
        ));
        let mut setup = Setup::saying(vec![heard(spoken, lang)]);
        setup.llm = Some(fake_llm);
        let (mut pipeline, log) = setup.build();

        let mut tuning = bundled_tuning();
        tuning.max_change_ratio = max_ratio;
        let mut req = request(lang, true);
        req.correction = Some(CorrectionRequest::new("Fix typos only.", tuning));
        pipeline.start(req).unwrap();
        let outcome = pipeline.finish().unwrap();

        assert_eq!(
            outcome.corrected, expected_corrected,
            "spoken={spoken:?} reply={reply:?} max_ratio={max_ratio}"
        );
        assert_eq!(
            outcome.transcript.final_text.as_deref(),
            Some(expected_text),
            "spoken={spoken:?} reply={reply:?} max_ratio={max_ratio}"
        );
        assert_eq!(log.lock().unwrap().inserted[0].0, expected_text);
    }
}

#[test]
fn llm_errors_fall_back_to_cleaned_text_without_failing_dictation() {
    let failures: [(&str, Arc<dyn LlmEngine>); 4] = [
        (
            "complete error",
            RecordingLlm::replying(|_| Err(AppError::llm("provider unavailable"))),
        ),
        (
            "stream error",
            RecordingLlm::replying(|_| {
                Ok(vec![
                    Ok(LlmChunk::text("We meet ")),
                    Err(AppError::network("connection reset")),
                ])
            }),
        ),
        (
            "engine-side cancelled error",
            RecordingLlm::replying(|_| Err(AppError::cancelled("upstream cancelled"))),
        ),
        (
            "truncated reply",
            RecordingLlm::replying(|_| {
                Ok(vec![
                    Ok(LlmChunk::text("We meet at noo")),
                    Ok(LlmChunk {
                        delta: String::new(),
                        is_final: true,
                        usage: None,
                        truncated: true,
                    }),
                ])
            }),
        ),
    ];

    for (label, llm) in failures {
        let mut setup = Setup::saying(vec![heard("Uh, we meet at noon", "en")]);
        setup.llm = Some(llm);
        let (mut pipeline, log) = setup.build();

        let mut req = request("en", true);
        req.correction = Some(correction_request("Fix typos only."));
        pipeline.start(req).unwrap();
        let outcome = pipeline
            .finish()
            .unwrap_or_else(|err| panic!("{label} must not fail dictation: {err}"));

        assert!(!outcome.corrected, "{label}");
        assert_eq!(
            outcome.transcript.final_text.as_deref(),
            Some("We meet at noon"),
            "{label}"
        );
        let log = log.lock().unwrap();
        assert_eq!(log.inserted[0].0, "We meet at noon", "{label}");
        assert!(
            matches!(log.events.last(), Some(PipelineEvent::Completed { outcome }) if !outcome.corrected),
            "{label}"
        );
    }
}

#[test]
fn cancelling_dictation_stops_ongoing_correction_and_inserts_nothing() {
    let gate = Arc::new(Gate::default());
    let chunks_pulled = Arc::new(AtomicUsize::new(0));
    let stream_dropped = Arc::new(AtomicBool::new(false));
    let llm = Arc::new(BlockingStreamLlm {
        gate: Arc::clone(&gate),
        chunks_pulled: Arc::clone(&chunks_pulled),
        stream_dropped: Arc::clone(&stream_dropped),
        calls: AtomicUsize::new(0),
        second_reply: Some("We meet at 4 pm".to_owned()),
    });

    let mut setup = Setup::saying(vec![
        heard("We meet at three", "en"),
        heard("We meet at four pm", "en"),
    ]);
    setup.heard = Some(vec![vec![0.5; 16]]);
    setup.llm = Some(llm);
    let (mut pipeline, log) = setup.build();
    let cancel = pipeline.cancel_handle();

    let mut req = request("en", true);
    req.correction = Some(correction_request("Fix typos only."));
    pipeline.start(req.clone()).unwrap();

    let cancel_gate = Arc::clone(&gate);
    let canceller = thread::spawn(move || {
        cancel_gate.wait_entered();
        cancel.cancel();
    });

    let started = Instant::now();
    let err = pipeline.finish().unwrap_err();
    canceller.join().unwrap();

    assert!(started.elapsed() < Duration::from_secs(2));
    assert_eq!(err.kind, ErrorKind::Cancelled);
    assert_eq!(pipeline.state(), DictationState::Idle);
    {
        let log = log.lock().unwrap();
        assert!(log.inserted.is_empty());
        assert!(matches!(
            log.events.last(),
            Some(PipelineEvent::Cancelled { .. })
        ));
    }

    gate.release();
    gate.wait_exited();
    assert!(stream_dropped.load(Ordering::SeqCst));
    assert_eq!(
        chunks_pulled.load(Ordering::SeqCst),
        2,
        "chunk 3 must never be pulled after cancellation"
    );

    pipeline.start(req).unwrap();
    let outcome = pipeline.finish().unwrap();
    assert!(outcome.corrected);
    assert_eq!(
        outcome.transcript.final_text.as_deref(),
        Some("We meet at 4 pm")
    );
    assert_eq!(log.lock().unwrap().inserted[0].0, "We meet at 4 pm");
}

#[test]
fn cancelling_dictation_calls_llm_interrupt_to_stop_blocked_calls_immediately() {
    for block_in_complete in [true, false] {
        let gate = Arc::new(Gate::default());
        let interrupt_calls = Arc::new(AtomicUsize::new(0));
        let llm = Arc::new(InterruptibleLlm {
            gate: Arc::clone(&gate),
            interrupt_calls: Arc::clone(&interrupt_calls),
            block_in_complete,
        });

        let mut setup = Setup::saying(vec![heard("We meet at three", "en")]);
        setup.llm = Some(llm);
        let (mut pipeline, log) = setup.build();
        let cancel = pipeline.cancel_handle();

        let mut req = request("en", true);
        req.correction = Some(correction_request("Fix typos only."));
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
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "block_in_complete={block_in_complete}"
        );
        assert_eq!(
            err.kind,
            ErrorKind::Cancelled,
            "block_in_complete={block_in_complete}"
        );
        assert_eq!(
            interrupt_calls.load(Ordering::SeqCst),
            1,
            "block_in_complete={block_in_complete}"
        );
        assert_eq!(pipeline.state(), DictationState::Idle);
        let log = log.lock().unwrap();
        assert!(log.inserted.is_empty());
        assert!(matches!(
            log.events.last(),
            Some(PipelineEvent::Cancelled { .. })
        ));
    }
}
