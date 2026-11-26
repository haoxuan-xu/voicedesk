//! Offline subprocess tests driving the compiled `llama-cpp-llm` binary without requiring model
//! weights: CLI validation, unavailability classification, wire validation, and EOF shutdown.

#![cfg(feature = "llama-cpp")]

use std::fs;
use std::io::{BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use dictation_api::LlmEngine;
use dictation_types::{ErrorKind, LlmCaps, LlmMessage, LlmRequest, ProviderId};
use llm_local::wire::{
    HelloReply, PROTOCOL_VERSION, Reply, decode_handshake_reply, decode_reply, read_raw_line,
    split_reply_prefix,
};
use llm_local::{
    Availability, LlmLocalConfig, SubprocessCommand, SubprocessLlmEngine, UnavailableReason,
};

const HELPER_BIN: &str = env!("CARGO_BIN_EXE_llama-cpp-llm");

fn temp_path(label: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "llm-local-llama-cpp-test-{}-{label}",
        std::process::id()
    ))
}

fn helper_args(model_path: &Path, device: &str) -> Vec<String> {
    vec![
        "--model".to_owned(),
        model_path.to_string_lossy().into_owned(),
        "--family".to_owned(),
        "hy-mt2".to_owned(),
        "--context-length".to_owned(),
        "512".to_owned(),
        "--batch-size".to_owned(),
        "128".to_owned(),
        "--gpu-layers".to_owned(),
        "0".to_owned(),
        "--device".to_owned(),
        device.to_owned(),
        "--threads".to_owned(),
        "1".to_owned(),
    ]
}

fn read_reply(reader: &mut BufReader<std::process::ChildStdout>, handshake: bool) -> Reply {
    loop {
        let line = read_raw_line(reader)
            .expect("reading helper stdout")
            .expect("helper exited before sending reply");
        let (_chatter, payload) = split_reply_prefix(&line);
        if let Some(payload) = payload {
            return if handshake {
                decode_handshake_reply(payload).expect("valid handshake reply")
            } else {
                decode_reply(payload).expect("valid wire reply")
            };
        }
    }
}

fn send_raw(stdin: &mut std::process::ChildStdin, line: &str) {
    stdin
        .write_all(line.as_bytes())
        .expect("writing line to helper stdin");
    stdin
        .write_all(b"\n")
        .expect("writing newline to helper stdin");
    stdin.flush().expect("flushing helper stdin");
}

#[test]
fn missing_or_unknown_cli_arguments_exit_with_usage_error() {
    let output = Command::new(HELPER_BIN)
        .output()
        .expect("run llama-cpp-llm with no args");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("missing required argument"), "{stderr}");

    let unknown_family = Command::new(HELPER_BIN)
        .args([
            "--model",
            "weights.gguf",
            "--family",
            "not-a-family",
            "--context-length",
            "512",
            "--batch-size",
            "128",
            "--gpu-layers",
            "0",
            "--device",
            "cpu",
            "--threads",
            "1",
        ])
        .output()
        .expect("run llama-cpp-llm with unknown family");
    assert!(!unknown_family.status.success());
    let family_stderr = String::from_utf8_lossy(&unknown_family.stderr);
    assert!(
        family_stderr.contains("not-a-family"),
        "expected unknown family diagnostic, got: {family_stderr}"
    );
}

#[test]
fn missing_corrupt_and_unsupported_device_report_unavailable_and_stay_reusable() {
    let config = LlmLocalConfig {
        availability_timeout_ms: 30_000,
        ..LlmLocalConfig::bundled().expect("bundled config")
    };

    let missing_path = temp_path("missing.gguf");
    let _ = fs::remove_file(&missing_path);
    let missing_engine = SubprocessLlmEngine::new(
        ProviderId::new("llama-cpp"),
        LlmCaps::new(true, true),
        SubprocessCommand::new(HELPER_BIN).with_args(helper_args(&missing_path, "cpu")),
        config.clone(),
    )
    .expect("engine");
    let avail = missing_engine.check_availability().expect("availability");
    assert!(
        matches!(
            avail,
            Availability::Unavailable {
                reason: UnavailableReason::ModelNotReady,
                detail: Some(_),
            }
        ),
        "expected ModelNotReady, got {avail:?}"
    );
    let err = missing_engine
        .complete_text(LlmRequest::new(vec![LlmMessage::user("hello")]))
        .expect_err("completion must fail when model file is missing");
    assert_eq!(err.kind, ErrorKind::ModelStore, "{err}");
    assert_eq!(
        missing_engine
            .check_availability()
            .expect("reused helper stays alive"),
        avail
    );
    missing_engine.shutdown();

    let corrupt_path = temp_path("corrupt.gguf");
    fs::write(&corrupt_path, b"not a valid gguf model file").expect("write corrupt file");
    let corrupt_engine = SubprocessLlmEngine::new(
        ProviderId::new("llama-cpp"),
        LlmCaps::new(true, true),
        SubprocessCommand::new(HELPER_BIN).with_args(helper_args(&corrupt_path, "cpu")),
        config.clone(),
    )
    .expect("engine");
    let avail = corrupt_engine.check_availability().expect("availability");
    assert!(
        matches!(
            avail,
            Availability::Unavailable {
                reason: UnavailableReason::Other,
                detail: Some(_),
            }
        ),
        "expected Other for corrupt model, got {avail:?}"
    );
    let err = corrupt_engine
        .complete_text(LlmRequest::new(vec![LlmMessage::user("hello")]))
        .expect_err("completion must fail for corrupt model");
    assert_eq!(err.kind, ErrorKind::LlmEngine, "{err}");
    corrupt_engine.shutdown();

    let bad_device_engine = SubprocessLlmEngine::new(
        ProviderId::new("llama-cpp"),
        LlmCaps::new(true, true),
        SubprocessCommand::new(HELPER_BIN)
            .with_args(helper_args(&corrupt_path, "no-such-compute-device")),
        config,
    )
    .expect("engine");
    let avail = bad_device_engine
        .check_availability()
        .expect("availability");
    assert!(
        matches!(
            avail,
            Availability::Unavailable {
                reason: UnavailableReason::UnsupportedHardware,
                detail: Some(_),
            }
        ),
        "expected UnsupportedHardware, got {avail:?}"
    );
    let err = bad_device_engine
        .complete_text(LlmRequest::new(vec![LlmMessage::user("hello")]))
        .expect_err("completion must fail for unavailable compute device");
    assert_eq!(err.kind, ErrorKind::Unsupported, "{err}");
    bad_device_engine.shutdown();

    let _ = fs::remove_file(&corrupt_path);
}

#[test]
fn protocol_validation_version_mismatch_and_eof_exit() {
    let missing_path = temp_path("protocol-missing.gguf");
    let _ = fs::remove_file(&missing_path);

    let mut child = Command::new(HELPER_BIN)
        .args(helper_args(&missing_path, "cpu"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("spawn llama-cpp-llm");

    let mut stdin = child.stdin.take().expect("stdin");
    let stdout = child.stdout.take().expect("stdout");
    let mut reader = BufReader::new(stdout);

    send_raw(&mut stdin, r#"{"type":"checkAvailability"}"#);
    let reply = read_reply(&mut reader, false);
    assert!(
        matches!(reply, Reply::Error(ref err) if err.kind == "validation"),
        "expected validation before handshake, got {reply:?}"
    );

    send_raw(
        &mut stdin,
        r#"{"type":"hello","protocolVersion":999,"futureFlag":true}"#,
    );
    let reply = read_reply(&mut reader, true);
    assert!(
        matches!(
            reply,
            Reply::Error(ref err) if err.kind == "unsupported" && err.retryable == Some(false)
        ),
        "expected non-retryable unsupported error, got {reply:?}"
    );

    send_raw(
        &mut stdin,
        r#"{"type":"hello","protocolVersion":1,"extra":true}"#,
    );
    let reply = read_reply(&mut reader, true);
    assert!(
        matches!(reply, Reply::Error(ref err) if err.kind == "validation"),
        "expected validation error for unknown field on hello v1, got {reply:?}"
    );

    send_raw(
        &mut stdin,
        &format!(r#"{{"type":"hello","protocolVersion":{PROTOCOL_VERSION}}}"#),
    );
    let reply = read_reply(&mut reader, true);
    assert_eq!(
        reply,
        Reply::Hello(HelloReply {
            protocol_version: PROTOCOL_VERSION,
        })
    );

    let invalid_requests = [
        "{not-json",
        r#"{"type":"unknownOp"}"#,
        r#"{"type":"checkAvailability","extra":true}"#,
        r#"{"type":"complete","messages":[]}"#,
        r#"{"type":"complete","messages":[{"role":"system","content":"only instructions"}]}"#,
        r#"{"type":"complete","messages":[{"role":"user","content":"hi"}],"temperature":-0.25}"#,
        r#"{"type":"complete","messages":[{"role":"user","content":"hi"}],"maxTokens":0}"#,
        r#"{"type":"complete","messages":[{"role":"user","content":"hi","extra":1}]}"#,
    ];
    for raw in invalid_requests {
        send_raw(&mut stdin, raw);
        let reply = read_reply(&mut reader, false);
        assert!(
            matches!(reply, Reply::Error(ref err) if err.kind == "validation"),
            "expected validation error for {raw}, got {reply:?}"
        );
    }

    send_raw(&mut stdin, r#"{"type":"checkAvailability"}"#);
    let reply = read_reply(&mut reader, false);
    assert!(
        matches!(reply, Reply::Availability(ref avail) if !avail.available && avail.reason == Some(UnavailableReason::ModelNotReady)),
        "expected ModelNotReady after recovery, got {reply:?}"
    );

    drop(stdin);
    let status = child.wait().expect("waiting for helper exit");
    assert!(
        status.success(),
        "helper must exit cleanly with status 0 on EOF, got {status}"
    );
}

#[cfg(unix)]
#[test]
fn closes_inherited_file_descriptors_on_startup() {
    let missing_path = temp_path("inherited-fd-missing.gguf");
    let _ = fs::remove_file(&missing_path);

    let mut fds = [-1 as libc::c_int; 2];
    // SAFETY: `fds` is a valid two-element array for `pipe`.
    assert_eq!(
        unsafe { libc::pipe(fds.as_mut_ptr()) },
        0,
        "pipe() failed: {}",
        std::io::Error::last_os_error()
    );
    let (probe_read, probe_write) = (fds[0], fds[1]);
    // SAFETY: both descriptors were returned by `pipe` above.
    unsafe {
        assert_eq!(libc::fcntl(probe_read, libc::F_SETFD, libc::FD_CLOEXEC), 0);
        assert_eq!(libc::fcntl(probe_write, libc::F_SETFD, 0), 0);
    }

    let mut child = Command::new(HELPER_BIN)
        .args(helper_args(&missing_path, "cpu"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("spawn llama-cpp-llm");

    // SAFETY: `probe_write` is owned by this test and closed once.
    unsafe {
        libc::close(probe_write);
    }

    let mut stdin = child.stdin.take().expect("stdin");
    let stdout = child.stdout.take().expect("stdout");
    let mut reader = BufReader::new(stdout);

    send_raw(
        &mut stdin,
        &format!(r#"{{"type":"hello","protocolVersion":{PROTOCOL_VERSION}}}"#),
    );
    let reply = read_reply(&mut reader, true);
    assert_eq!(
        reply,
        Reply::Hello(HelloReply {
            protocol_version: PROTOCOL_VERSION,
        })
    );
    assert!(
        matches!(child.try_wait(), Ok(None)),
        "llama-cpp-llm must still be alive before checking probe pipe EOF"
    );

    let eof_result = wait_for_pipe_eof(probe_read, std::time::Duration::from_secs(5));
    // SAFETY: `probe_read` is owned by this test and closed once.
    unsafe {
        libc::close(probe_read);
    }
    if let Err(err) = eof_result {
        let _ = child.kill();
        let _ = child.wait();
        panic!("llama-cpp-llm kept inherited pipe write end open while alive: {err}");
    }
    assert!(
        matches!(child.try_wait(), Ok(None)),
        "llama-cpp-llm should still be running after closing inherited descriptors"
    );

    drop(stdin);
    let status = child.wait().expect("waiting for helper exit");
    assert!(
        status.success(),
        "helper must exit cleanly with status 0 on EOF, got {status}"
    );
}

#[cfg(unix)]
fn wait_for_pipe_eof(read_fd: libc::c_int, timeout: std::time::Duration) -> Result<(), String> {
    let timeout_ms = libc::c_int::try_from(timeout.as_millis()).unwrap_or(libc::c_int::MAX);
    let mut pfd = libc::pollfd {
        fd: read_fd,
        events: libc::POLLIN,
        revents: 0,
    };
    loop {
        // SAFETY: `pfd` is a valid single `pollfd`.
        let ready = unsafe { libc::poll(&raw mut pfd, 1, timeout_ms) };
        if ready < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(format!("poll failed: {err}"));
        }
        if ready == 0 {
            return Err(format!("timed out after {timeout:?} waiting for pipe EOF"));
        }
        let mut byte = [0u8; 1];
        // SAFETY: `read_fd` is valid and `byte` has length 1.
        let n = unsafe { libc::read(read_fd, byte.as_mut_ptr().cast(), byte.len()) };
        if n == 0 {
            return Ok(());
        }
        if n < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(format!("read failed: {err}"));
        }
        return Err(format!("unexpectedly read {n} byte(s) from probe pipe"));
    }
}
