use std::env;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use asr_local::{BackendSpec, ModelBackend, RecognitionTimeoutTuning, RecognitionTuning};
use dictation_api::{AsrEngine, AsrSession};
use dictation_types::{AppResult, CancelToken, ErrorKind, ModelDescriptor, ProviderId};
use engine_worker::{WorkerBackend, WorkerCommand};

use crate::engine::TestEngine;
use crate::support::{
    BAD_REPLY_FLAG, HANG, PATIENCE, STOP_PROCESS, engine_for, engine_with, entry, field, folder,
    options, sound, starts, tuning, wait_for_start, worker_backend,
};

pub fn a_load_the_engine_refuses_is_reported_as_the_engine_said_it() {
    let engine = engine_for(&entry("model-a", "fail"));
    let err = engine.load().expect_err("the load fails");
    assert_eq!(err.kind, ErrorKind::ChecksumMismatch, "{err}");
    assert_eq!(err.message, "the weights are damaged");
    assert!(!engine.is_loaded());
}

pub fn an_engine_that_stops_its_process_while_loading_only_fails_the_load() {
    let model = entry("model-a", "stop-process");
    let engine = engine_for(&model);
    let err = engine.load().expect_err("the load fails");
    assert_eq!(err.kind, ErrorKind::AsrEngine, "{err}");
    assert!(err.message.contains("model-a"), "{err}");
    assert!(!engine.is_loaded());
    let err = engine
        .transcribe(&sound(0.0), options("is"))
        .expect_err("the load fails again");
    assert_eq!(err.kind, ErrorKind::AsrEngine, "{err}");
}

pub fn an_engine_that_stops_its_process_while_recognising_only_fails_that_recognition() {
    let engine = engine_for(&entry("model-a", "ok"));
    let before = engine
        .transcribe(&sound(0.0), options("is"))
        .unwrap()
        .raw_text;

    let err = engine
        .transcribe(&sound(STOP_PROCESS + 1.0), options("is"))
        .expect_err("the worker is gone");
    assert_eq!(err.kind, ErrorKind::AsrEngine, "{err}");
    assert!(!engine.is_loaded(), "a dead worker is not a loaded model");

    let after = engine
        .transcribe(&sound(0.0), options("is"))
        .unwrap()
        .raw_text;
    assert!(engine.is_loaded());
    assert_ne!(
        field(&before, "pid"),
        field(&after, "pid"),
        "a fresh worker"
    );
    assert_eq!(field(&before, "sum"), field(&after, "sum"));
}

pub fn a_worker_program_that_does_not_exist_fails_the_load() {
    let model = entry("model-a", "ok");
    let backend = WorkerBackend::new(
        Arc::new(TestEngine),
        WorkerCommand::new("no-such-folder/no-such-worker"),
    );
    let err = backend
        .load(&model, &folder(&model), &tuning(), &CancelToken::new())
        .err()
        .expect("nothing to start");
    assert_eq!(err.kind, ErrorKind::AsrEngine, "{err}");
    assert!(err.message.contains("no-such-worker"), "{err}");
}

pub fn a_worker_program_missing_beside_this_program_is_reported_with_its_place() {
    let err =
        WorkerCommand::beside_current_program("engine-worker").expect_err("there is none here");
    assert_eq!(err.kind, ErrorKind::NotFound, "{err}");
    let folder = env::current_exe().unwrap();
    let folder = folder.parent().unwrap().display().to_string();
    assert!(err.message.contains(&folder), "{err}");
    assert!(err.message.contains("engine-worker"), "{err}");
}

pub fn a_worker_built_without_the_engine_says_so() {
    let mut model = entry("model-a", "ok");
    model.engine = ProviderId::new("some-other-engine");
    struct OtherEngine;
    impl BackendSpec for OtherEngine {
        fn engine_id(&self) -> ProviderId {
            ProviderId::new("some-other-engine")
        }
        fn check(&self, _: &ModelDescriptor) -> AppResult<()> {
            Ok(())
        }
    }
    let me = env::current_exe().unwrap();
    let backend = WorkerBackend::new(Arc::new(OtherEngine), WorkerCommand::new(me));
    let mut other_tuning = tuning();
    other_tuning
        .execution_providers
        .insert("some-other-engine".to_owned(), "test-processor".to_owned());
    let err = backend
        .load(&model, &folder(&model), &other_tuning, &CancelToken::new())
        .err()
        .expect("the worker has no such engine");
    assert_eq!(err.kind, ErrorKind::Unsupported, "{err}");
    assert!(err.message.contains("some-other-engine"), "{err}");
}

pub fn worker_crash_and_unexpected_reply_are_retryable_while_engine_failures_keep_their_flag() {
    let refusal = engine_for(&entry("model-a", "fail"))
        .load()
        .expect_err("refused load");
    assert_eq!(refusal.kind, ErrorKind::ChecksumMismatch, "{refusal}");
    assert!(!refusal.retryable, "normal refusal must not be retryable");

    let load_crash = engine_for(&entry("model-a", "stop-process"))
        .load()
        .expect_err("crashing load");
    assert_eq!(load_crash.kind, ErrorKind::AsrEngine, "{load_crash}");
    assert!(
        load_crash.retryable,
        "load crash must be retryable so fallback engines run: {load_crash}"
    );

    let batch_engine = engine_for(&entry("model-a", "ok"));
    let batch_crash = batch_engine
        .transcribe(&sound(STOP_PROCESS + 1.0), options("is"))
        .expect_err("crashing batch recognition");
    assert_eq!(batch_crash.kind, ErrorKind::AsrEngine, "{batch_crash}");
    assert!(
        batch_crash.retryable,
        "batch worker crash must be retryable so fallback engines run: {batch_crash}"
    );

    let mut stream_model = entry("stream-crash", "ok");
    stream_model
        .engine_settings
        .push(("supportsStreaming".to_owned(), "true".to_owned()));
    let stream_engine = engine_with(&stream_model, tuning());
    let mut stream_opts = options("is");
    stream_opts.streaming = true;
    let mut session: Box<dyn AsrSession> = stream_engine.start(stream_opts).unwrap();
    let _ = session.push_audio(&sound(STOP_PROCESS + 1.0));
    let deadline = Instant::now() + PATIENCE;
    let stream_crash = loop {
        assert!(
            Instant::now() < deadline,
            "timed out waiting for streaming crash error"
        );
        match session.push_audio(&[]) {
            Err(err) => break err,
            Ok(_) => thread::sleep(Duration::from_millis(5)),
        }
    };
    assert_eq!(stream_crash.kind, ErrorKind::AsrEngine, "{stream_crash}");
    assert!(
        stream_crash.retryable,
        "streaming worker crash must be retryable so fallback engines run: {stream_crash}"
    );
    drop(session);

    let missing_backend = WorkerBackend::new(
        Arc::new(TestEngine),
        WorkerCommand::new("no-such-folder/no-such-worker"),
    );
    let model = entry("model-a", "ok");
    let start_err = missing_backend
        .load(&model, &folder(&model), &tuning(), &CancelToken::new())
        .err()
        .expect("missing worker");
    assert!(
        start_err.retryable,
        "worker launch failure must be retryable: {start_err}"
    );

    // SAFETY: worker_process runs tests sequentially on the main thread.
    unsafe { env::set_var(BAD_REPLY_FLAG, "1") };
    let loaded = worker_backend()
        .load(&model, &folder(&model), &tuning(), &CancelToken::new())
        .expect("bad-reply worker answers load");
    // SAFETY: restore immediately after spawning the bad-reply worker.
    unsafe { env::remove_var(BAD_REPLY_FLAG) };
    let protocol_err = loaded
        .recognise(&sound(0.0), 16_000, &options("is"), &CancelToken::new())
        .expect_err("unexpected reply must fail");
    assert!(
        protocol_err.retryable,
        "unexpected worker reply must be retryable: {protocol_err}"
    );
}

pub fn worker_crash_does_not_reload_before_returning_retryable_error() {
    let engine = engine_for(&entry("model-crash-no-reload", "ok"));
    let _ = engine.transcribe(&sound(0.0), options("is")).unwrap();
    let starts_before = starts();

    let err = engine
        .transcribe(&sound(STOP_PROCESS + 1.0), options("is"))
        .expect_err("crashing worker must fail");
    let starts_after = starts();
    assert_eq!(err.kind, ErrorKind::AsrEngine, "{err}");
    assert!(err.retryable, "worker crash must be retryable: {err}");
    assert!(!engine.is_loaded());
    assert_eq!(
        starts_after - starts_before,
        1,
        "worker crash must not trigger an extra reload + retry before returning"
    );

    let mut stream_model = entry("stream-start-crash-no-reload", "ok");
    stream_model
        .engine_settings
        .push(("supportsStreaming".to_owned(), "true".to_owned()));
    stream_model
        .engine_settings
        .push(("crashOnStart".to_owned(), "true".to_owned()));
    let stream_engine = engine_for(&stream_model);
    let _ = stream_engine
        .transcribe(&sound(0.0), options("is"))
        .unwrap();
    let stream_starts_before = starts();

    let mut stream_opts = options("is");
    stream_opts.streaming = true;
    let err = stream_engine
        .start(stream_opts)
        .err()
        .expect("crashing start_session must fail");
    let stream_starts_after = starts();
    assert_eq!(err.kind, ErrorKind::AsrEngine, "{err}");
    assert!(err.retryable, "start crash must be retryable: {err}");
    assert!(!stream_engine.is_loaded());
    assert_eq!(
        stream_starts_after - stream_starts_before,
        1,
        "streaming start crash must not reload before returning"
    );

    let cancel_engine = engine_with(
        &entry("model-cancel-still-reloads", "ok"),
        RecognitionTuning {
            recognition_timeout: RecognitionTimeoutTuning {
                base_ms: 10_000,
                audio_multiplier: 0.0,
                max_ms: 10_000,
                cancel_grace_ms: 250,
            },
            ..tuning()
        },
    );
    let initial = cancel_engine
        .transcribe(&sound(0.0), options("is"))
        .unwrap();
    let initial_pid = field(&initial.raw_text, "pid").to_owned();

    let begun = starts();
    let first_engine = cancel_engine.clone();
    let first = thread::spawn(move || first_engine.transcribe(&sound(HANG - 1.0), options("is")));
    wait_for_start(begun);
    cancel_engine.interrupt();

    let second_engine = cancel_engine.clone();
    let second = thread::spawn(move || second_engine.transcribe(&sound(0.0), options("is")));

    let first_err = first.join().unwrap().expect_err("first was cancelled");
    assert_eq!(first_err.kind, ErrorKind::Cancelled, "{first_err}");
    let second_ok = second
        .join()
        .unwrap()
        .expect("recognition queued behind a killed cancel must reload and succeed");
    assert_ne!(
        field(&second_ok.raw_text, "pid"),
        initial_pid,
        "reloaded worker must be a fresh process"
    );
}
