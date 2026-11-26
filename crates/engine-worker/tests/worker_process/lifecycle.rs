use std::env;
use std::io::stdout;
use std::process::ExitCode;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use asr_local::{RecognitionTimeoutTuning, RecognitionTuning};
use dictation_api::AsrEngine;
use dictation_types::ErrorKind;

use crate::support::{
    CANCELLABLE, CHILD_FLAG, HANG, MAIN_FLAG, PATIENCE, engine_for, engine_with, entry, field,
    is_running, options, sound, starts, tuning, wait_for_start,
};

/// Prints its worker's id, then gets the worker stuck in a recognition that never ends.
pub fn act_as_main_program() -> ExitCode {
    let engine = engine_for(&entry("model-a", "ok"));
    let text = engine
        .transcribe(&sound(0.0), options("is"))
        .expect("a first recognition")
        .raw_text;
    println!("{}", field(&text, "pid"));
    std::io::Write::flush(&mut stdout()).ok();
    engine.transcribe(&sound(HANG - 1.0), options("is")).ok();
    ExitCode::FAILURE
}

pub fn a_stuck_worker_ends_when_the_main_program_dies() {
    use std::io::BufRead;
    let mut main_program = std::process::Command::new(env::current_exe().unwrap())
        .env_remove(CHILD_FLAG)
        .env(MAIN_FLAG, "1")
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("the stand-in main program starts");
    let mut line = String::new();
    std::io::BufReader::new(main_program.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let worker = line.trim().to_owned();
    assert!(is_running(&worker), "no worker '{worker}'");
    thread::sleep(Duration::from_millis(300));
    main_program.kill().unwrap();
    main_program.wait().unwrap();
    let started = Instant::now();
    while is_running(&worker) {
        assert!(
            started.elapsed() < PATIENCE,
            "the worker outlived the main program"
        );
        thread::sleep(Duration::from_millis(50));
    }
}

pub fn a_recognition_that_hangs_can_be_stopped_and_the_next_one_works() {
    let engine = engine_for(&entry("model-a", "ok"));
    let before = engine
        .transcribe(&sound(0.0), options("is"))
        .unwrap()
        .raw_text;

    let running = engine.clone();
    let begun = starts();
    let recognition = thread::spawn(move || running.transcribe(&sound(HANG - 1.0), options("is")));
    wait_for_start(begun);
    AsrEngine::interrupt(&engine);
    let err = recognition.join().unwrap().expect_err("it was stopped");
    assert_eq!(err.kind, ErrorKind::Cancelled, "{err}");
    assert!(!engine.is_loaded());

    let after = engine
        .transcribe(&sound(0.0), options("is"))
        .unwrap()
        .raw_text;
    assert_ne!(
        field(&before, "pid"),
        field(&after, "pid"),
        "a fresh worker"
    );
}

pub fn a_load_that_takes_longer_than_allowed_is_given_up() {
    let limit_ms = 300;
    let engine = engine_with(
        &entry("model-a", "hang"),
        RecognitionTuning {
            load_timeout_ms: limit_ms,
            ..tuning()
        },
    );
    let started = Instant::now();
    let err = engine.load().expect_err("it never finishes");
    assert_eq!(err.kind, ErrorKind::Timeout, "{err}");
    assert!(err.message.contains("model-a"), "{err}");
    assert!(started.elapsed() >= Duration::from_millis(limit_ms));
    assert!(started.elapsed() < PATIENCE, "given up far too late");
    assert!(!engine.is_loaded());
}

pub fn a_load_that_hangs_can_be_stopped() {
    let engine = engine_for(&entry("model-a", "hang"));
    let loading = engine.clone();
    let begun = starts();
    let load = thread::spawn(move || loading.load());
    wait_for_start(begun);
    AsrEngine::interrupt(&engine);
    let err = load.join().unwrap().expect_err("it was stopped");
    assert_eq!(err.kind, ErrorKind::Cancelled, "{err}");
    assert!(!engine.is_loaded());
}

pub fn a_time_limit_does_not_disturb_a_load_that_finishes_in_time() {
    let engine = engine_with(
        &entry("model-a", "ok"),
        RecognitionTuning {
            load_timeout_ms: 20_000,
            ..tuning()
        },
    );
    let started = Instant::now();
    engine.load().unwrap();
    assert!(
        started.elapsed() < Duration::from_millis(10_000),
        "waited for the limit"
    );
    let text = engine
        .transcribe(&sound(0.0), options("is"))
        .unwrap()
        .raw_text;
    assert_eq!(field(&text, "n"), "4000", "{text}");
}

pub fn interrupting_when_nothing_runs_leaves_the_worker_alone() {
    let engine = engine_for(&entry("model-a", "ok"));
    let before = engine
        .transcribe(&sound(0.0), options("is"))
        .unwrap()
        .raw_text;
    engine.interrupt();
    assert!(engine.is_loaded());
    let after = engine
        .transcribe(&sound(0.0), options("is"))
        .unwrap()
        .raw_text;
    assert_eq!(field(&before, "pid"), field(&after, "pid"));
}

pub fn unloading_the_model_ends_its_worker() {
    let engine = engine_for(&entry("model-a", "ok"));
    let text = engine
        .transcribe(&sound(0.0), options("is"))
        .unwrap()
        .raw_text;
    let pid = field(&text, "pid").to_owned();
    assert!(is_running(&pid));
    assert!(engine.unload().unwrap());
    assert!(!is_running(&pid), "the worker outlived its model");
}

pub fn a_recognition_that_takes_longer_than_allowed_times_out_and_recovers() {
    let limit_ms = 250;
    let engine = engine_with(
        &entry("model-a", "ok"),
        RecognitionTuning {
            recognition_timeout: RecognitionTimeoutTuning {
                base_ms: limit_ms,
                audio_multiplier: 0.0,
                max_ms: 500,
                cancel_grace_ms: 200,
            },
            ..tuning()
        },
    );
    let before = engine
        .transcribe(&sound(0.0), options("is"))
        .unwrap()
        .raw_text;

    let started = Instant::now();
    let (tx, rx) = mpsc::channel();
    let running = engine.clone();
    thread::spawn(move || {
        let _ = tx.send(running.transcribe(&sound(HANG - 1.0), options("is")));
    });
    let outcome = rx
        .recv_timeout(Duration::from_secs(3))
        .expect("hung recognition did not time out within 3s");
    let err = outcome.expect_err("hung recognition must fail with timeout");
    assert_eq!(err.kind, ErrorKind::Timeout, "{err}");
    assert!(err.retryable, "recognition timeout must be retryable");
    assert!(started.elapsed() >= Duration::from_millis(limit_ms));
    assert!(!engine.is_loaded(), "timed-out worker must be discarded");

    let after = engine
        .transcribe(&sound(0.0), options("is"))
        .unwrap()
        .raw_text;
    assert_ne!(
        field(&before, "pid"),
        field(&after, "pid"),
        "a fresh worker"
    );
}

pub fn cancelling_a_cancellable_recognition_reuses_the_loaded_worker_without_reloading() {
    let engine = engine_for(&entry("model-a", "ok"));
    let before = engine
        .transcribe(&sound(0.0), options("is"))
        .unwrap()
        .raw_text;

    let running = engine.clone();
    let begun = starts();
    let recognition =
        thread::spawn(move || running.transcribe(&sound(CANCELLABLE - 0.1), options("is")));
    wait_for_start(begun);
    AsrEngine::interrupt(&engine);
    let err = recognition.join().unwrap().expect_err("it was stopped");
    assert_eq!(err.kind, ErrorKind::Cancelled, "{err}");
    assert!(
        engine.is_loaded(),
        "cancelling an interruptible recognition must keep the model loaded"
    );

    let after = engine
        .transcribe(&sound(0.0), options("is"))
        .unwrap()
        .raw_text;
    assert_eq!(
        field(&before, "pid"),
        field(&after, "pid"),
        "the same worker process must serve the next recognition"
    );
}
