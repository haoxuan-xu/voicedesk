use std::fs;
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use dictation_api::LlmEngine;
use dictation_types::{ErrorKind, LlmCaps, ProviderId};
use llm_local::{LlmLocalConfig, SubprocessCommand, SubprocessLlmEngine};

use crate::support::{
    PATIENCE, default_config, engine_with, helper_command, is_running, temp_file, user_request,
    wait_for_marker_pid, wait_until_exited,
};

pub fn helper_exiting_mid_stream_fails_with_llm_engine_and_next_call_recovers() {
    let state = temp_file("crash-state");
    let engine = engine_with(
        helper_command("crash-first-launch", None, Some(&state)),
        default_config(),
    );

    let mut stream = engine.complete(user_request("normal")).unwrap();
    let first = stream.next().unwrap().unwrap();
    assert_eq!(first.delta, "partial-");
    assert!(!first.is_final);

    let err = stream.next().unwrap().unwrap_err();
    assert_eq!(err.kind, ErrorKind::LlmEngine, "{err}");
    assert!(stream.next().is_none());
    drop(stream);

    let recovered = engine.complete_text(user_request("pid")).unwrap().text;
    assert!(recovered.parse::<u32>().is_ok(), "{recovered}");
    let _ = fs::remove_file(&state);
}

pub fn helper_exiting_during_handshake_fails_with_llm_engine() {
    let engine = engine_with(
        helper_command("exit-on-hello", None, None),
        default_config(),
    );
    let err = engine.complete_text(user_request("pid")).unwrap_err();
    assert_eq!(err.kind, ErrorKind::LlmEngine, "{err}");

    let err = engine.check_availability().unwrap_err();
    assert_eq!(err.kind, ErrorKind::LlmEngine, "{err}");
}

pub fn malformed_json_invalid_utf8_and_unexpected_replies_fail_with_llm_engine() {
    let engine = engine_with(helper_command("normal", None, None), default_config());
    for bad_prompt in ["malformed-json", "invalid-utf8", "unexpected-reply"] {
        let err = engine.complete_text(user_request(bad_prompt)).unwrap_err();
        assert_eq!(err.kind, ErrorKind::LlmEngine, "{bad_prompt}: {err}");
    }
    assert!(
        engine
            .complete_text(user_request("pid"))
            .unwrap()
            .text
            .parse::<u32>()
            .is_ok()
    );

    let marker = temp_file("malformed-marker");
    let state = temp_file("malformed-state");
    let recovering = engine_with(
        helper_command("malformed-first-launch", Some(&marker), Some(&state)),
        default_config(),
    );
    let err = recovering.complete_text(user_request("pid")).unwrap_err();
    assert_eq!(err.kind, ErrorKind::LlmEngine, "{err}");
    wait_until_exited(&wait_for_marker_pid(&marker));
    assert!(
        recovering
            .complete_text(user_request("pid"))
            .unwrap()
            .text
            .parse::<u32>()
            .is_ok()
    );
    let _ = fs::remove_file(&marker);
    let _ = fs::remove_file(&state);

    let marker_avail = temp_file("unexpected-avail-marker");
    let bad_avail = engine_with(
        helper_command("unexpected-on-availability", Some(&marker_avail), None),
        default_config(),
    );
    let err = bad_avail.check_availability().unwrap_err();
    assert_eq!(err.kind, ErrorKind::LlmEngine, "{err}");
    wait_until_exited(&wait_for_marker_pid(&marker_avail));
    let _ = fs::remove_file(&marker_avail);

    let marker_hello = temp_file("unexpected-hello-marker");
    let bad_hello = engine_with(
        helper_command("unexpected-on-hello", Some(&marker_hello), None),
        default_config(),
    );
    let err = bad_hello.check_availability().unwrap_err();
    assert_eq!(err.kind, ErrorKind::LlmEngine, "{err}");
    wait_until_exited(&wait_for_marker_pid(&marker_hello));
    let _ = fs::remove_file(&marker_hello);

    let missing_reason = engine_with(
        helper_command("invalid-availability-missing-reason", None, None),
        default_config(),
    );
    let err = missing_reason.check_availability().unwrap_err();
    assert_eq!(err.kind, ErrorKind::LlmEngine, "{err}");
}

pub fn handshake_timeout_fails_with_timeout_and_kills_helper() {
    let marker = temp_file("handshake-timeout");
    let config = LlmLocalConfig {
        handshake_timeout_ms: 200,
        ..default_config()
    };
    let engine = engine_with(helper_command("hang-on-hello", Some(&marker), None), config);

    let started = Instant::now();
    let err = engine.complete_text(user_request("pid")).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Timeout, "{err}");
    assert!(started.elapsed() >= Duration::from_millis(150));
    assert!(started.elapsed() < PATIENCE);

    wait_until_exited(&wait_for_marker_pid(&marker));
    let _ = fs::remove_file(&marker);
}

pub fn availability_timeout_fails_with_timeout_and_kills_helper() {
    let marker = temp_file("avail-timeout");
    let config = LlmLocalConfig {
        availability_timeout_ms: 200,
        ..default_config()
    };
    let engine = engine_with(
        helper_command("hang-on-availability", Some(&marker), None),
        config,
    );

    let started = Instant::now();
    let err = engine.check_availability().unwrap_err();
    assert_eq!(err.kind, ErrorKind::Timeout, "{err}");
    assert!(started.elapsed() >= Duration::from_millis(150));
    assert!(started.elapsed() < PATIENCE);

    wait_until_exited(&wait_for_marker_pid(&marker));
    let _ = fs::remove_file(&marker);
}

pub fn idle_timeout_triggers_before_first_chunk_and_mid_stream_but_not_on_steady_stream() {
    let marker_first = temp_file("idle-before-first");
    let fast_timeout = LlmLocalConfig {
        idle_timeout_ms: 200,
        ..default_config()
    };
    let engine = engine_with(
        helper_command("normal", Some(&marker_first), None),
        fast_timeout.clone(),
    );
    let err = engine
        .complete_text(user_request("hang-before-first"))
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Timeout, "{err}");
    wait_until_exited(&wait_for_marker_pid(&marker_first));
    let _ = fs::remove_file(&marker_first);

    let marker_mid = temp_file("idle-mid-stream");
    let engine_mid = engine_with(
        helper_command("normal", Some(&marker_mid), None),
        fast_timeout,
    );
    let mut stream = engine_mid
        .complete(user_request("hang-mid-stream"))
        .unwrap();
    assert_eq!(stream.next().unwrap().unwrap().delta, "chunk-1");
    let err = stream.next().unwrap().unwrap_err();
    assert_eq!(err.kind, ErrorKind::Timeout, "{err}");
    assert!(stream.next().is_none());
    drop(stream);
    wait_until_exited(&wait_for_marker_pid(&marker_mid));
    let _ = fs::remove_file(&marker_mid);

    let steady_config = LlmLocalConfig {
        idle_timeout_ms: 400,
        ..default_config()
    };
    let steady = engine_with(helper_command("normal", None, None), steady_config);
    let completion = steady.complete_text(user_request("steady-stream")).unwrap();
    assert_eq!(completion.text, "abcd");
}

pub fn handshake_version_mismatch_fails_with_unsupported_and_kills_helper() {
    let marker = temp_file("version-mismatch");
    let engine = engine_with(
        helper_command("version-mismatch", Some(&marker), None),
        default_config(),
    );
    let err = engine.complete_text(user_request("pid")).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Unsupported, "{err}");
    assert!(err.message.contains("99"), "{err}");
    assert!(err.message.contains("1"), "{err}");
    wait_until_exited(&wait_for_marker_pid(&marker));
    let _ = fs::remove_file(&marker);

    let marker_err = temp_file("hello-error-unsupported");
    let rejecting = engine_with(
        helper_command("hello-error-unsupported", Some(&marker_err), None),
        default_config(),
    );
    let err = rejecting.check_availability().unwrap_err();
    assert_eq!(err.kind, ErrorKind::Unsupported, "{err}");
    assert!(err.message.contains("too old"), "{err}");
    wait_until_exited(&wait_for_marker_pid(&marker_err));
    let _ = fs::remove_file(&marker_err);
}

pub fn dropping_stream_mid_response_terminates_helper_and_next_call_starts_fresh() {
    let marker = temp_file("drop-cancel");
    let engine = engine_with(
        helper_command("normal", Some(&marker), None),
        default_config(),
    );

    let mut stream = engine.complete(user_request("hang-mid-stream")).unwrap();
    assert_eq!(stream.next().unwrap().unwrap().delta, "chunk-1");
    let hung_pid = wait_for_marker_pid(&marker);
    assert!(is_running(&hung_pid));

    drop(stream);
    wait_until_exited(&hung_pid);

    let fresh_pid = engine.complete_text(user_request("pid")).unwrap().text;
    assert_ne!(fresh_pid, hung_pid);
    let _ = fs::remove_file(&marker);
}

/// Per-stage timeout for interrupt tests, far longer than [`INTERRUPT_WAIT_LIMIT`] so heavy load
/// cannot trigger an engine timeout before cancellation runs, while still proving `interrupt()`
/// returns well before the engine would time out.
const INTERRUPT_BLOCK_TIMEOUT_MS: u64 = 60_000;

/// Upper bound when waiting on synchronization signals or cancellation cleanup under heavy load.
const INTERRUPT_WAIT_LIMIT: Duration = PATIENCE;

fn interrupt_test_config() -> LlmLocalConfig {
    LlmLocalConfig {
        handshake_timeout_ms: INTERRUPT_BLOCK_TIMEOUT_MS,
        availability_timeout_ms: INTERRUPT_BLOCK_TIMEOUT_MS,
        idle_timeout_ms: INTERRUPT_BLOCK_TIMEOUT_MS,
        ..LlmLocalConfig::bundled().unwrap()
    }
}

pub fn interrupt_cancels_blocked_completion_handshake_and_availability_and_leaves_idle_alone() {
    let idle_engine = Arc::new(engine_with(
        helper_command("normal", None, None),
        interrupt_test_config(),
    ));
    let before = idle_engine.complete_text(user_request("pid")).unwrap().text;
    idle_engine.interrupt();
    let after = idle_engine.complete_text(user_request("pid")).unwrap().text;
    assert_eq!(before, after);

    let marker_stream = temp_file("interrupt-stream");
    let stream_engine = Arc::new(engine_with(
        helper_command("normal", Some(&marker_stream), None),
        interrupt_test_config(),
    ));
    let (chunk_seen_tx, chunk_seen_rx) = mpsc::channel();
    let worker_engine = Arc::clone(&stream_engine);
    let handle = thread::spawn(move || {
        let mut stream = worker_engine
            .complete(user_request("hang-mid-stream"))
            .unwrap();
        assert_eq!(stream.next().unwrap().unwrap().delta, "chunk-1");
        chunk_seen_tx.send(()).unwrap();
        stream.next().unwrap()
    });
    chunk_seen_rx
        .recv_timeout(INTERRUPT_WAIT_LIMIT)
        .expect("worker did not receive chunk-1 before interrupt");
    let pid = wait_for_marker_pid(&marker_stream);
    let started = Instant::now();
    let as_trait: &dyn LlmEngine = &*stream_engine;
    as_trait.interrupt();
    let err = handle.join().unwrap().unwrap_err();
    assert_eq!(err.kind, ErrorKind::Cancelled, "{err}");
    assert!(started.elapsed() < INTERRUPT_WAIT_LIMIT);
    wait_until_exited(&pid);
    let next_pid = stream_engine
        .complete_text(user_request("pid"))
        .unwrap()
        .text;
    assert_ne!(next_pid, pid);
    let _ = fs::remove_file(&marker_stream);

    let marker_hello = temp_file("interrupt-hello");
    let hello_engine = Arc::new(engine_with(
        helper_command("hang-on-hello", Some(&marker_hello), None),
        interrupt_test_config(),
    ));
    let worker_hello = Arc::clone(&hello_engine);
    let handle = thread::spawn(move || worker_hello.complete_text(user_request("pid")));
    let pid = wait_for_marker_pid(&marker_hello);
    let started = Instant::now();
    hello_engine.interrupt();
    let err = handle.join().unwrap().unwrap_err();
    assert_eq!(err.kind, ErrorKind::Cancelled, "{err}");
    assert!(started.elapsed() < INTERRUPT_WAIT_LIMIT);
    wait_until_exited(&pid);
    let _ = fs::remove_file(&marker_hello);

    let marker_avail = temp_file("interrupt-avail");
    let avail_engine = Arc::new(engine_with(
        helper_command("hang-on-availability", Some(&marker_avail), None),
        interrupt_test_config(),
    ));
    let worker_avail = Arc::clone(&avail_engine);
    let handle = thread::spawn(move || worker_avail.check_availability());
    let pid = wait_for_marker_pid(&marker_avail);
    let started = Instant::now();
    avail_engine.interrupt();
    let err = handle.join().unwrap().unwrap_err();
    assert_eq!(err.kind, ErrorKind::Cancelled, "{err}");
    assert!(started.elapsed() < INTERRUPT_WAIT_LIMIT);
    wait_until_exited(&pid);
    let _ = fs::remove_file(&marker_avail);
}

pub fn missing_binary_and_invalid_inputs_and_shutdown_cleanup() {
    let missing = engine_with(
        SubprocessCommand::new("nonexistent-dir/no-such-llm-helper"),
        default_config(),
    );
    let err = missing.complete_text(user_request("hi")).unwrap_err();
    assert_eq!(err.kind, ErrorKind::NotFound, "{err}");

    let valid_cmd = helper_command("normal", None, None);
    let err = SubprocessLlmEngine::new(
        ProviderId::new(""),
        LlmCaps::new(true, true),
        valid_cmd.clone(),
        default_config(),
    )
    .err()
    .unwrap();
    assert_eq!(err.kind, ErrorKind::Validation);

    let mut bad_caps = LlmCaps::new(true, true);
    bad_caps.max_context_tokens = Some(0);
    let err = SubprocessLlmEngine::new(
        ProviderId::new("p"),
        bad_caps,
        valid_cmd.clone(),
        default_config(),
    )
    .err()
    .unwrap();
    assert_eq!(err.kind, ErrorKind::Validation);

    let err = SubprocessLlmEngine::new(
        ProviderId::new("p"),
        LlmCaps::new(true, true),
        SubprocessCommand::new(""),
        default_config(),
    )
    .err()
    .unwrap();
    assert_eq!(err.kind, ErrorKind::Validation);

    let mut bad_config = default_config();
    bad_config.idle_timeout_ms = 0;
    let err = SubprocessLlmEngine::new(
        ProviderId::new("p"),
        LlmCaps::new(true, true),
        valid_cmd,
        bad_config,
    )
    .err()
    .unwrap();
    assert_eq!(err.kind, ErrorKind::Validation);

    let engine = engine_with(helper_command("normal", None, None), default_config());
    let mut bad_req = user_request("hi");
    bad_req.temperature = Some(f32::NAN);
    let err = engine.complete_text(bad_req).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Validation);

    let pid1 = engine.complete_text(user_request("pid")).unwrap().text;
    assert!(is_running(&pid1));
    engine.shutdown();
    wait_until_exited(&pid1);

    let pid2 = engine.complete_text(user_request("pid")).unwrap().text;
    assert_ne!(pid2, pid1);
    assert!(is_running(&pid2));
    drop(engine);
    wait_until_exited(&pid2);
}

pub fn close_cancels_before_spawn_and_during_startup_race() {
    let marker = temp_file("close-before-spawn");
    let engine = engine_with(
        helper_command("hang-on-availability", Some(&marker), None),
        interrupt_test_config(),
    );
    engine.close();
    let started = Instant::now();
    let err = engine.check_availability().unwrap_err();
    assert_eq!(err.kind, ErrorKind::Cancelled, "{err}");
    assert!(started.elapsed() < INTERRUPT_WAIT_LIMIT);
    assert!(!marker.exists(), "closed engine must never spawn a helper");

    for delay_ms in [0_u64, 1, 2, 5, 10] {
        let marker = temp_file(&format!("close-race-{delay_ms}"));
        let engine = Arc::new(engine_with(
            helper_command("hang-on-hello", Some(&marker), None),
            interrupt_test_config(),
        ));
        let worker = Arc::clone(&engine);
        let handle = thread::spawn(move || worker.check_availability());
        if delay_ms > 0 {
            thread::sleep(Duration::from_millis(delay_ms));
        }
        let started = Instant::now();
        engine.close();
        let err = handle.join().unwrap().unwrap_err();
        assert_eq!(err.kind, ErrorKind::Cancelled, "delay {delay_ms}ms: {err}");
        assert!(started.elapsed() < INTERRUPT_WAIT_LIMIT);
        if let Ok(pid) = fs::read_to_string(&marker) {
            let pid = pid.trim();
            if !pid.is_empty() {
                wait_until_exited(pid);
            }
        }
        let _ = fs::remove_file(&marker);
    }
}
