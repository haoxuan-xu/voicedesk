use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use asr_local::{RecognitionTimeoutTuning, RecognitionTuning};
use dictation_api::{AsrEngine, AsrSession};
use dictation_types::{ErrorKind, Language, Term, TermId, TermKind, Transcript};

use crate::support::{
    HANG, PATIENCE, STOP_PROCESS, engine_with, entry, field, is_running, options, sound, starts,
    tuning, wait_for_start,
};

fn streaming_entry(id: &str) -> dictation_types::ModelDescriptor {
    let mut model = entry(id, "ok");
    model
        .engine_settings
        .push(("supportsStreaming".to_owned(), "true".to_owned()));
    model
}

fn streaming_options(spec: &str) -> dictation_types::AsrOptions {
    let mut opts = options(spec);
    opts.streaming = true;
    opts
}

fn push_and_wait_partial(
    session: &mut Box<dyn AsrSession>,
    samples: &[f32],
    expected_substring: &str,
) -> Transcript {
    if let Some(transcript) = session.push_audio(samples).expect("push audio")
        && transcript.raw_text.contains(expected_substring)
    {
        return transcript;
    }
    let deadline = Instant::now() + PATIENCE;
    while Instant::now() < deadline {
        if let Some(transcript) = session.push_audio(&[]).expect("poll partial")
            && transcript.raw_text.contains(expected_substring)
        {
            return transcript;
        }
        thread::sleep(Duration::from_millis(5));
    }
    panic!(
        "timed out waiting for partial containing '{expected_substring}', last={:?}",
        session.partial_transcript()
    );
}

pub fn streaming_session_emits_partials_finishes_and_reuses_worker() {
    let mut t = tuning();
    t.partial_min_interval_ms = 75;
    let engine = engine_with(&streaming_entry("stream-ok"), t);

    let mut opts = streaming_options("ta+is");
    opts.hotwords.push(
        Term::new(
            TermId::new("1"),
            "Reykjavik",
            TermKind::default(),
            Language::parse("is").unwrap(),
        )
        .unwrap(),
    );

    let mut session = engine.start(opts).expect("streaming session opens");
    let first_chunk = sound(0.25);
    let partial1 = push_and_wait_partial(&mut session, &first_chunk, "draft-1");
    assert!(partial1.is_partial);
    assert_eq!(partial1.segments.len(), 1);
    assert!(!partial1.segments[0].is_final);
    assert_eq!(field(&partial1.segments[0].text, "n"), "4000");
    assert_eq!(field(&partial1.segments[0].text, "min"), "75");
    assert_eq!(field(&partial1.segments[0].text, "langs"), "ta+is");
    assert_eq!(field(&partial1.segments[0].text, "hot"), "Reykjavik");

    let cached = session
        .partial_transcript()
        .expect("partial snapshot")
        .expect("cached partial");
    assert_eq!(cached.raw_text, partial1.raw_text);

    let second_chunk = sound(0.5);
    let partial2 = push_and_wait_partial(&mut session, &second_chunk, "draft-2");
    assert!(partial2.is_partial);
    assert_eq!(partial2.segments.len(), 2);
    assert!(partial2.segments[0].is_final);
    assert!(!partial2.segments[1].is_final);
    let pid_from_partial = field(&partial2.segments[0].text, "pid").to_owned();
    assert_ne!(pid_from_partial, std::process::id().to_string());
    assert_eq!(field(&partial2.segments[1].text, "n"), "8000");

    let final_transcript = session.finish().expect("finish succeeds");
    assert!(!final_transcript.is_partial);
    assert_eq!(final_transcript.segments.len(), 2);
    assert!(final_transcript.segments.iter().all(|s| s.is_final));
    assert_eq!(
        field(&final_transcript.segments[1].text, "pid"),
        pid_from_partial
    );
    assert_eq!(field(&final_transcript.segments[1].text, "n"), "8000");

    let err = engine
        .start(streaming_options("sw"))
        .err()
        .expect("refused language fails cleanly");
    assert_eq!(err.kind, ErrorKind::Unsupported, "{err}");

    let mut cancelled = engine.start(streaming_options("is")).unwrap();
    let _ = push_and_wait_partial(&mut cancelled, &sound(0.1), "draft-1");
    cancelled.cancel().unwrap();

    let batch = engine.transcribe(&sound(0.0), options("is")).unwrap();
    assert_eq!(field(&batch.raw_text, "pid"), pid_from_partial);
}

pub fn interrupting_or_crashing_a_streaming_session_recovers_with_a_fresh_worker() {
    let engine = engine_with(&streaming_entry("stream-recover"), tuning());
    let first = engine.transcribe(&sound(0.0), options("is")).unwrap();
    let first_pid = field(&first.raw_text, "pid").to_owned();

    let mut crashing = engine.start(streaming_options("is")).unwrap();
    let _ = crashing.push_audio(&sound(STOP_PROCESS + 1.0));
    let deadline = Instant::now() + PATIENCE;
    let mut saw_error = false;
    while Instant::now() < deadline {
        match crashing.push_audio(&[]) {
            Err(err) => {
                assert_eq!(err.kind, ErrorKind::AsrEngine, "{err}");
                saw_error = true;
                break;
            }
            Ok(_) => thread::sleep(Duration::from_millis(5)),
        }
    }
    assert!(saw_error, "crash during streaming must surface an error");
    drop(crashing);

    let after_crash = engine.transcribe(&sound(0.0), options("is")).unwrap();
    let second_pid = field(&after_crash.raw_text, "pid").to_owned();
    assert_ne!(second_pid, first_pid);

    let seen = starts();
    let mut hung = engine.start(streaming_options("is")).unwrap();
    wait_for_start(seen);
    hung.push_audio(&sound(HANG - 1.0)).unwrap();
    let interrupter = engine.clone();
    let handle = thread::spawn(move || {
        thread::sleep(Duration::from_millis(50));
        interrupter.interrupt();
    });
    let err = hung.finish().expect_err("interrupt stops finish");
    assert_eq!(err.kind, ErrorKind::Cancelled, "{err}");
    handle.join().unwrap();
    drop(hung);

    let recovered = engine.transcribe(&sound(0.0), options("is")).unwrap();
    let third_pid = field(&recovered.raw_text, "pid").to_owned();
    assert_ne!(third_pid, second_pid);
}

pub fn streaming_finish_timeout_kills_worker_and_returns_retryable_timeout() {
    let engine = engine_with(
        &streaming_entry("stream-timeout"),
        RecognitionTuning {
            recognition_timeout: RecognitionTimeoutTuning {
                base_ms: 250,
                audio_multiplier: 0.0,
                max_ms: 500,
                cancel_grace_ms: 200,
            },
            ..tuning()
        },
    );
    let mut session = engine.start(streaming_options("is")).unwrap();
    session.push_audio(&sound(HANG - 1.0)).unwrap();

    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(session.finish());
    });
    let outcome = rx
        .recv_timeout(Duration::from_secs(3))
        .expect("hung streaming finish did not time out within 3s");
    let err = outcome.expect_err("hung streaming finish must fail with timeout");
    assert_eq!(err.kind, ErrorKind::Timeout, "{err}");
    assert!(err.retryable, "streaming timeout must be retryable");

    let recovered = engine.transcribe(&sound(0.0), options("is")).unwrap();
    assert!(!recovered.raw_text.is_empty());
}

pub fn interrupting_a_responsive_streaming_session_reuses_the_loaded_worker() {
    let engine = engine_with(&streaming_entry("stream-cancel-reuse"), tuning());
    let before = engine.transcribe(&sound(0.0), options("is")).unwrap();
    let before_pid = field(&before.raw_text, "pid").to_owned();

    let mut session = engine.start(streaming_options("is")).unwrap();
    let _ = push_and_wait_partial(&mut session, &sound(0.25), "draft-1");
    engine.interrupt();
    session.cancel().unwrap();
    drop(session);

    assert!(
        engine.is_loaded(),
        "interrupting a responsive streaming session must keep the model loaded"
    );
    let after = engine.transcribe(&sound(0.0), options("is")).unwrap();
    assert_eq!(
        field(&after.raw_text, "pid"),
        before_pid,
        "the same worker process must serve the next recognition"
    );
}

pub fn cancelling_just_started_streaming_session_kills_worker_when_cancel_reply_hangs() {
    let mut model = streaming_entry("stream-start-cancel-hang");
    model
        .engine_settings
        .push(("startDelayMs".to_owned(), "80".to_owned()));
    model
        .engine_settings
        .push(("hangOnCancel".to_owned(), "true".to_owned()));
    let grace_ms = 250;
    let engine = engine_with(
        &model,
        RecognitionTuning {
            recognition_timeout: RecognitionTimeoutTuning {
                base_ms: 10_000,
                audio_multiplier: 0.0,
                max_ms: 10_000,
                cancel_grace_ms: grace_ms,
            },
            ..tuning()
        },
    );
    let before = engine.transcribe(&sound(0.0), options("is")).unwrap();
    let before_pid = field(&before.raw_text, "pid").to_owned();

    let seen = starts();
    let (tx, rx) = mpsc::channel();
    let runner = engine.clone();
    thread::spawn(move || {
        let _ = tx.send(runner.start(streaming_options("is")).map(|_| ()));
    });
    wait_for_start(seen);
    let cancelled_at = Instant::now();
    engine.interrupt();

    let outcome = rx
        .recv_timeout(Duration::from_secs(3))
        .expect("cancelling a just-started session whose cancel reply hangs must time out");
    let err = outcome.expect_err("cancelled start must return Cancelled");
    assert_eq!(err.kind, ErrorKind::Cancelled, "{err}");
    assert!(
        cancelled_at.elapsed() >= Duration::from_millis(grace_ms),
        "must wait the cancel grace period before killing the worker"
    );
    assert!(!engine.is_loaded(), "hung worker must be discarded");
    assert!(
        !is_running(&before_pid),
        "worker process must be killed once cancel grace expires"
    );

    let after = engine.transcribe(&sound(0.0), options("is")).unwrap();
    assert_ne!(field(&after.raw_text, "pid"), before_pid);
}

pub fn cancelling_just_started_streaming_session_reuses_worker_when_cancel_reply_is_prompt() {
    let mut model = streaming_entry("stream-start-cancel-reuse");
    model
        .engine_settings
        .push(("startDelayMs".to_owned(), "80".to_owned()));
    let engine = engine_with(
        &model,
        RecognitionTuning {
            recognition_timeout: RecognitionTimeoutTuning {
                base_ms: 10_000,
                audio_multiplier: 0.0,
                max_ms: 10_000,
                cancel_grace_ms: 500,
            },
            ..tuning()
        },
    );
    let before = engine.transcribe(&sound(0.0), options("is")).unwrap();
    let before_pid = field(&before.raw_text, "pid").to_owned();

    let seen = starts();
    let (tx, rx) = mpsc::channel();
    let runner = engine.clone();
    thread::spawn(move || {
        let _ = tx.send(runner.start(streaming_options("is")).map(|_| ()));
    });
    wait_for_start(seen);
    engine.interrupt();

    let outcome = rx
        .recv_timeout(Duration::from_secs(3))
        .expect("prompt cancel cleanup must finish quickly");
    let err = outcome.expect_err("cancelled start must return Cancelled");
    assert_eq!(err.kind, ErrorKind::Cancelled, "{err}");
    assert!(
        engine.is_loaded(),
        "responsive worker must stay loaded after polite cancel"
    );

    let after = engine.transcribe(&sound(0.0), options("is")).unwrap();
    assert_eq!(
        field(&after.raw_text, "pid"),
        before_pid,
        "responsive worker must be reused"
    );
}
