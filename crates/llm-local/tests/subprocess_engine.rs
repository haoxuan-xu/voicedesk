//! Integration tests for [`llm_local::SubprocessLlmEngine`].
//!
//! Launches this test binary itself with `--helper` as a fake local LLM subprocess.

#[path = "subprocess_engine/failures.rs"]
mod failures;
#[path = "subprocess_engine/fake_helper.rs"]
mod fake_helper;
#[path = "subprocess_engine/fake_helper_complete.rs"]
mod fake_helper_complete;
#[path = "subprocess_engine/support.rs"]
mod support;

use std::env;
use std::panic::catch_unwind;
use std::process::{ExitCode, exit};
use std::sync::Arc;
use std::thread;

use dictation_api::LlmEngine;
use dictation_types::{
    ErrorKind, LlmCaps, LlmMessage, LlmRequest, ModelId, ProviderId, TokenUsage,
};
use llm_local::{Availability, UnavailableReason};

use support::{
    PATIENCE, default_config, engine_with, helper_command, is_running, kill_externally,
    user_request, wait_until_exited,
};

fn streaming_completion_delivers_chunks_in_order_and_preserves_request_fields() {
    let engine = engine_with(helper_command("normal", None, None), default_config());
    assert_eq!(engine.id(), ProviderId::new("test-local-llm"));
    assert_eq!(engine.capabilities(), LlmCaps::new(true, true));
    assert_eq!(engine.config(), &default_config());
    assert_eq!(engine.command(), &helper_command("normal", None, None));

    let chunks: Vec<_> = engine
        .complete(user_request("multi-script-stream"))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(chunks.len(), 5);
    assert_eq!(chunks[0].delta, "こんにちは、");
    assert!(!chunks[0].is_final);
    assert_eq!(chunks[0].usage, None);
    assert_eq!(chunks[1].delta, "مرحبا ");
    assert_eq!(chunks[2].delta, "Γειά ");
    assert_eq!(chunks[3].delta, "🚀");
    assert!(!chunks[3].is_final);
    assert_eq!(chunks[4].delta, "");
    assert!(chunks[4].is_final);
    assert_eq!(chunks[4].usage, Some(TokenUsage::new(14, 9)));

    let mut full = LlmRequest::new(vec![
        LlmMessage::system("Fix typos."),
        LlmMessage::assistant("Previous"),
        LlmMessage::user("echo-fields"),
    ])
    .with_model(ModelId::new("local-7b"));
    full.temperature = Some(0.35);
    full.max_tokens = Some(96);
    full.stream = Some(true);

    let echoed = engine.complete_text(full).unwrap().text;
    assert!(echoed.contains("model=local-7b"), "{echoed}");
    assert!(echoed.contains("roles=system,assistant,user"), "{echoed}");
    assert!(
        echoed.contains("contents=Fix typos./Previous/echo-fields"),
        "{echoed}"
    );
    assert!(echoed.contains("temp=0.35"), "{echoed}");
    assert!(echoed.contains("max=96"), "{echoed}");
    assert!(echoed.contains("stream=true"), "{echoed}");
    assert!(
        !echoed.contains(&format!("pid={}|", std::process::id())),
        "helper must run in a child process: {echoed}"
    );
}

fn completion_reports_token_usage_both_explicit_and_computed_and_absent() {
    let engine = engine_with(helper_command("normal", None, None), default_config());

    let explicit = engine
        .complete_text(user_request("multi-script-stream"))
        .unwrap();
    assert_eq!(explicit.text, "こんにちは、مرحبا Γειά 🚀");
    assert_eq!(explicit.usage, Some(TokenUsage::new(14, 9)));

    let computed = engine
        .complete_text(user_request("usage-computed-total"))
        .unwrap();
    assert_eq!(computed.text, "ok");
    assert_eq!(computed.usage, Some(TokenUsage::new(11, 7)));

    let empty = engine
        .complete_text(user_request("empty-done-with-usage"))
        .unwrap();
    assert_eq!(empty.text, "");
    assert_eq!(empty.usage, Some(TokenUsage::new(5, 0)));

    let absent = engine.complete_text(user_request("usage-none")).unwrap();
    assert_eq!(absent.text, "no-usage");
    assert_eq!(absent.usage, None);
    assert!(!absent.truncated);

    let truncated = engine.complete_text(user_request("truncated")).unwrap();
    assert_eq!(truncated.text, "cut-off");
    assert_eq!(truncated.usage, Some(TokenUsage::new(8, 4)));
    assert!(truncated.truncated);
}

fn healthy_helper_is_reused_across_requests_including_after_clean_error_replies() {
    let engine = engine_with(helper_command("normal", None, None), default_config());

    assert_eq!(
        engine.check_availability().unwrap(),
        Availability::Available
    );
    let pid_first = engine.complete_text(user_request("pid")).unwrap().text;
    assert!(is_running(&pid_first));

    let err = engine
        .complete_text(user_request("rate-limited-error"))
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::RateLimited);
    assert_eq!(err.message, "too many requests");
    assert!(err.retryable);

    let mut mid_err_stream = engine.complete(user_request("mid-stream-error")).unwrap();
    assert_eq!(
        mid_err_stream.next().unwrap().unwrap().delta,
        "before-error"
    );
    let mid_err = mid_err_stream.next().unwrap().unwrap_err();
    assert_eq!(mid_err.kind, ErrorKind::LlmEngine);
    assert_eq!(mid_err.message, "context limit reached");
    assert!(!mid_err.retryable);
    assert!(mid_err_stream.next().is_none());
    drop(mid_err_stream);

    let pid_second = engine.complete_text(user_request("pid")).unwrap().text;
    assert_eq!(pid_first, pid_second);
}

fn helper_dying_while_idle_and_concurrent_requests_work_cleanly() {
    let engine = engine_with(helper_command("normal", None, None), default_config());
    let first_pid = engine.complete_text(user_request("pid")).unwrap().text;
    assert!(is_running(&first_pid));
    kill_externally(&first_pid);
    let second_pid = engine.complete_text(user_request("pid")).unwrap().text;
    assert_ne!(first_pid, second_pid);
    wait_until_exited(&first_pid);
    drop(engine);
    wait_until_exited(&second_pid);

    let shared = Arc::new(engine_with(
        helper_command("normal", None, None),
        default_config(),
    ));
    let a = Arc::clone(&shared);
    let b = Arc::clone(&shared);
    let t1 = thread::spawn(move || a.complete_text(user_request("slow-pid")).unwrap().text);
    let t2 = thread::spawn(move || b.complete_text(user_request("slow-pid")).unwrap().text);
    let pid_a = t1.join().unwrap();
    let pid_b = t2.join().unwrap();
    assert_ne!(pid_a, pid_b);
    drop(shared);
    wait_until_exited(&pid_a);
    wait_until_exited(&pid_b);
}

fn stray_and_non_utf8_chatter_on_stdout_is_ignored() {
    let engine = engine_with(helper_command("chatter", None, None), default_config());
    let completion = engine.complete_text(user_request("anything")).unwrap();
    assert_eq!(completion.text, "clean reply");
}

fn availability_query_reports_available_and_every_unavailable_reason() {
    let available = engine_with(helper_command("normal", None, None), default_config());
    let status = available.check_availability().unwrap();
    assert_eq!(status, Availability::Available);
    assert!(status.is_available());

    let cases = [
        (
            "unavailable-os",
            UnavailableReason::UnsupportedOsVersion,
            Some("requires a newer operating system"),
        ),
        (
            "unavailable-disabled",
            UnavailableReason::FeatureDisabled,
            Some("feature is turned off in settings"),
        ),
        (
            "unavailable-hardware",
            UnavailableReason::UnsupportedHardware,
            None,
        ),
        (
            "unavailable-model-not-ready",
            UnavailableReason::ModelNotReady,
            Some("assets downloading"),
        ),
        (
            "unavailable-other",
            UnavailableReason::Other,
            Some("temporarily unavailable"),
        ),
    ];
    for (mode, expected_reason, expected_detail) in cases {
        let engine = engine_with(helper_command(mode, None, None), default_config());
        let status = engine.check_availability().unwrap();
        assert!(!status.is_available(), "{mode}");
        assert_eq!(
            status,
            Availability::Unavailable {
                reason: expected_reason,
                detail: expected_detail.map(str::to_owned),
            },
            "{mode}"
        );
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().collect();
    if args.get(1).map(String::as_str) == Some("--helper") {
        return fake_helper::run(&args[2..]);
    }

    thread::spawn(|| {
        thread::sleep(PATIENCE * 6);
        eprintln!("llm-local subprocess integration tests hung past safety deadline");
        exit(1);
    });

    let tests: &[(&str, fn())] = &[
        (
            "streaming_completion_delivers_chunks_in_order_and_preserves_request_fields",
            streaming_completion_delivers_chunks_in_order_and_preserves_request_fields,
        ),
        (
            "completion_reports_token_usage_both_explicit_and_computed_and_absent",
            completion_reports_token_usage_both_explicit_and_computed_and_absent,
        ),
        (
            "healthy_helper_is_reused_across_requests_including_after_clean_error_replies",
            healthy_helper_is_reused_across_requests_including_after_clean_error_replies,
        ),
        (
            "helper_dying_while_idle_and_concurrent_requests_work_cleanly",
            helper_dying_while_idle_and_concurrent_requests_work_cleanly,
        ),
        (
            "stray_and_non_utf8_chatter_on_stdout_is_ignored",
            stray_and_non_utf8_chatter_on_stdout_is_ignored,
        ),
        (
            "availability_query_reports_available_and_every_unavailable_reason",
            availability_query_reports_available_and_every_unavailable_reason,
        ),
        (
            "helper_exiting_mid_stream_fails_with_llm_engine_and_next_call_recovers",
            failures::helper_exiting_mid_stream_fails_with_llm_engine_and_next_call_recovers,
        ),
        (
            "helper_exiting_during_handshake_fails_with_llm_engine",
            failures::helper_exiting_during_handshake_fails_with_llm_engine,
        ),
        (
            "malformed_json_invalid_utf8_and_unexpected_replies_fail_with_llm_engine",
            failures::malformed_json_invalid_utf8_and_unexpected_replies_fail_with_llm_engine,
        ),
        (
            "handshake_timeout_fails_with_timeout_and_kills_helper",
            failures::handshake_timeout_fails_with_timeout_and_kills_helper,
        ),
        (
            "availability_timeout_fails_with_timeout_and_kills_helper",
            failures::availability_timeout_fails_with_timeout_and_kills_helper,
        ),
        (
            "idle_timeout_triggers_before_first_chunk_and_mid_stream_but_not_on_steady_stream",
            failures::idle_timeout_triggers_before_first_chunk_and_mid_stream_but_not_on_steady_stream,
        ),
        (
            "handshake_version_mismatch_fails_with_unsupported_and_kills_helper",
            failures::handshake_version_mismatch_fails_with_unsupported_and_kills_helper,
        ),
        (
            "dropping_stream_mid_response_terminates_helper_and_next_call_starts_fresh",
            failures::dropping_stream_mid_response_terminates_helper_and_next_call_starts_fresh,
        ),
        (
            "interrupt_cancels_blocked_completion_handshake_and_availability_and_leaves_idle_alone",
            failures::interrupt_cancels_blocked_completion_handshake_and_availability_and_leaves_idle_alone,
        ),
        (
            "missing_binary_and_invalid_inputs_and_shutdown_cleanup",
            failures::missing_binary_and_invalid_inputs_and_shutdown_cleanup,
        ),
        (
            "close_cancels_before_spawn_and_during_startup_race",
            failures::close_cancels_before_spawn_and_during_startup_race,
        ),
    ];

    let mut failed = 0;
    for (name, test) in tests {
        let passed = catch_unwind(test).is_ok();
        println!("test {name} ... {}", if passed { "ok" } else { "FAILED" });
        failed += usize::from(!passed);
    }
    println!("{} passed, {failed} failed", tests.len() - failed);
    if failed == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
