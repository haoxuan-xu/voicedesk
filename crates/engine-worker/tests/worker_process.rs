//! This test re-runs itself as the worker process, so it has its own entry point instead of
//! the usual test harness.

use std::env;
use std::io::{BufReader, stdin};
use std::panic::catch_unwind;
use std::process::{ExitCode, exit};
use std::sync::Arc;
use std::thread;

use asr_local::ModelBackend;
use engine_worker::serve;

#[path = "worker_process/engine.rs"]
mod engine;
#[path = "worker_process/failures.rs"]
mod failures;
#[path = "worker_process/lifecycle.rs"]
mod lifecycle;
#[path = "worker_process/recognition.rs"]
mod recognition;
#[path = "worker_process/streaming.rs"]
mod streaming;
#[path = "worker_process/support.rs"]
mod support;
#[path = "worker_process/waiting.rs"]
mod waiting;

use engine::TestEngine;
use support::*;

fn act_as_bad_reply_worker() -> ExitCode {
    use std::io::{BufRead, Write, stdout};
    let mut out = stdout().lock();
    let stdin = stdin();
    let mut lines = stdin.lock().lines();
    if lines.next().is_some() {
        let _ = writeln!(out, "engine-worker-reply \"loaded\"");
        let _ = out.flush();
    }
    if lines.next().is_some() {
        let _ = writeln!(out, "engine-worker-reply \"loaded\"");
        let _ = out.flush();
    }
    ExitCode::SUCCESS
}

fn act_as_segments_reply_worker() -> ExitCode {
    use std::io::{BufRead, BufReader, Read, Write, stdout};
    let mut out = stdout().lock();
    let mut reader = BufReader::new(stdin());
    let mut line = String::new();
    let mut round = 0usize;
    loop {
        line.clear();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            break;
        }
        let req: serde_json::Value = serde_json::from_str(line.trim()).expect("valid request JSON");
        if req.get("load").is_some() {
            let _ = writeln!(out, "engine-worker-reply \"loaded\"");
            let _ = out.flush();
            continue;
        }
        if let Some(rec) = req.get("recognise") {
            let count = rec["samples"].as_u64().unwrap_or(0) as usize;
            let mut buf = vec![0u8; count * size_of::<f32>()];
            reader.read_exact(&mut buf).expect("read audio samples");
            let reply = match round {
                0 => serde_json::json!({
                    "textSegments": ["He said", "\"", "hello", ",", "world", "\""]
                }),
                1 => serde_json::json!({
                    "textSegments": ["你好", " ", "世界"]
                }),
                _ => serde_json::json!({
                    "textSegments": ["  ", ""]
                }),
            };
            round += 1;
            let _ = writeln!(out, "engine-worker-reply {reply}");
            let _ = out.flush();
        }
    }
    ExitCode::SUCCESS
}

fn main() -> ExitCode {
    if env::var_os(BAD_REPLY_FLAG).is_some() {
        return act_as_bad_reply_worker();
    }
    if env::var_os(SEGMENTS_REPLY_FLAG).is_some() {
        return act_as_segments_reply_worker();
    }
    if env::var_os(CHILD_FLAG).is_some() {
        let engines: Vec<Arc<dyn ModelBackend>> = vec![Arc::new(TestEngine)];
        let output = engine_worker::reply_output().expect("replies can be sent");
        return match serve(&engines, BufReader::new(stdin()), output) {
            Ok(()) => ExitCode::SUCCESS,
            Err(_) => ExitCode::FAILURE,
        };
    }
    // SAFETY: nothing else runs yet, so no other thread reads the environment.
    unsafe { env::set_var(CHILD_FLAG, "1") };
    if env::var_os(MAIN_FLAG).is_some() {
        return lifecycle::act_as_main_program();
    }
    let starts = env::temp_dir().join(format!("engine-worker-starts-{}", std::process::id()));
    let _ = std::fs::remove_file(&starts);
    // SAFETY: as above.
    unsafe { env::set_var(STARTS_FILE, &starts) };
    thread::spawn(|| {
        thread::sleep(PATIENCE * 6);
        eprintln!("the tests took too long; something hangs");
        exit(1);
    });

    let tests: &[(&str, fn())] = &[
        (
            "what_is_recognised_arrives_intact",
            recognition::what_is_recognised_arrives_intact,
        ),
        (
            "per_engine_execution_provider_reaches_the_worker_for_that_engine",
            recognition::per_engine_execution_provider_reaches_the_worker_for_that_engine,
        ),
        (
            "words_to_listen_for_reach_the_engine_unless_switched_off",
            recognition::words_to_listen_for_reach_the_engine_unless_switched_off,
        ),
        (
            "one_worker_serves_recognition_after_recognition",
            recognition::one_worker_serves_recognition_after_recognition,
        ),
        (
            "a_load_the_engine_refuses_is_reported_as_the_engine_said_it",
            failures::a_load_the_engine_refuses_is_reported_as_the_engine_said_it,
        ),
        (
            "an_engine_that_stops_its_process_while_loading_only_fails_the_load",
            failures::an_engine_that_stops_its_process_while_loading_only_fails_the_load,
        ),
        (
            "an_engine_that_stops_its_process_while_recognising_only_fails_that_recognition",
            failures::an_engine_that_stops_its_process_while_recognising_only_fails_that_recognition,
        ),
        (
            "a_recognition_that_hangs_can_be_stopped_and_the_next_one_works",
            lifecycle::a_recognition_that_hangs_can_be_stopped_and_the_next_one_works,
        ),
        (
            "a_recognition_that_takes_longer_than_allowed_times_out_and_recovers",
            lifecycle::a_recognition_that_takes_longer_than_allowed_times_out_and_recovers,
        ),
        (
            "cancelling_a_cancellable_recognition_reuses_the_loaded_worker_without_reloading",
            lifecycle::cancelling_a_cancellable_recognition_reuses_the_loaded_worker_without_reloading,
        ),
        (
            "a_load_that_takes_longer_than_allowed_is_given_up",
            lifecycle::a_load_that_takes_longer_than_allowed_is_given_up,
        ),
        (
            "a_stuck_worker_ends_when_the_main_program_dies",
            lifecycle::a_stuck_worker_ends_when_the_main_program_dies,
        ),
        (
            "a_load_that_hangs_can_be_stopped",
            lifecycle::a_load_that_hangs_can_be_stopped,
        ),
        (
            "a_time_limit_does_not_disturb_a_load_that_finishes_in_time",
            lifecycle::a_time_limit_does_not_disturb_a_load_that_finishes_in_time,
        ),
        (
            "interrupting_when_nothing_runs_leaves_the_worker_alone",
            lifecycle::interrupting_when_nothing_runs_leaves_the_worker_alone,
        ),
        (
            "a_recognition_stopped_while_waiting_for_another_leaves_the_worker_alone",
            waiting::a_recognition_stopped_while_waiting_for_another_leaves_the_worker_alone,
        ),
        (
            "a_recognition_stopped_while_waiting_for_one_that_ended_the_worker_says_it_was_stopped",
            waiting::a_recognition_stopped_while_waiting_for_one_that_ended_the_worker_says_it_was_stopped,
        ),
        (
            "what_an_engine_prints_on_the_reply_stream_is_not_taken_for_a_reply",
            recognition::what_an_engine_prints_on_the_reply_stream_is_not_taken_for_a_reply,
        ),
        (
            "a_worker_program_that_does_not_exist_fails_the_load",
            failures::a_worker_program_that_does_not_exist_fails_the_load,
        ),
        (
            "a_worker_program_missing_beside_this_program_is_reported_with_its_place",
            failures::a_worker_program_missing_beside_this_program_is_reported_with_its_place,
        ),
        (
            "a_worker_built_without_the_engine_says_so",
            failures::a_worker_built_without_the_engine_says_so,
        ),
        (
            "worker_crash_and_unexpected_reply_are_retryable_while_engine_failures_keep_their_flag",
            failures::worker_crash_and_unexpected_reply_are_retryable_while_engine_failures_keep_their_flag,
        ),
        (
            "worker_crash_does_not_reload_before_returning_retryable_error",
            failures::worker_crash_does_not_reload_before_returning_retryable_error,
        ),
        (
            "unloading_the_model_ends_its_worker",
            lifecycle::unloading_the_model_ends_its_worker,
        ),
        (
            "a_system_provided_model_loads_and_recognises_in_a_worker_without_a_local_folder",
            recognition::a_system_provided_model_loads_and_recognises_in_a_worker_without_a_local_folder,
        ),
        (
            "batch_text_segments_reply_preserves_segments_for_rust_text_joining",
            recognition::batch_text_segments_reply_preserves_segments_for_rust_text_joining,
        ),
        (
            "streaming_session_emits_partials_finishes_and_reuses_worker",
            streaming::streaming_session_emits_partials_finishes_and_reuses_worker,
        ),
        (
            "interrupting_or_crashing_a_streaming_session_recovers_with_a_fresh_worker",
            streaming::interrupting_or_crashing_a_streaming_session_recovers_with_a_fresh_worker,
        ),
        (
            "streaming_finish_timeout_kills_worker_and_returns_retryable_timeout",
            streaming::streaming_finish_timeout_kills_worker_and_returns_retryable_timeout,
        ),
        (
            "interrupting_a_responsive_streaming_session_reuses_the_loaded_worker",
            streaming::interrupting_a_responsive_streaming_session_reuses_the_loaded_worker,
        ),
        (
            "cancelling_just_started_streaming_session_kills_worker_when_cancel_reply_hangs",
            streaming::cancelling_just_started_streaming_session_kills_worker_when_cancel_reply_hangs,
        ),
        (
            "cancelling_just_started_streaming_session_reuses_worker_when_cancel_reply_is_prompt",
            streaming::cancelling_just_started_streaming_session_reuses_worker_when_cancel_reply_is_prompt,
        ),
    ];
    let mut failed = 0;
    for (name, test) in tests {
        let passed = catch_unwind(test).is_ok();
        println!("test {name} ... {}", if passed { "ok" } else { "FAILED" });
        failed += usize::from(!passed);
    }
    println!("{} passed, {failed} failed", tests.len() - failed);
    let _ = std::fs::remove_file(&starts);
    if failed == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
