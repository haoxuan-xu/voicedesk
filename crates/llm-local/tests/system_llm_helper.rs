//! Real-subprocess integration tests driving the compiled Swift `system-llm` helper through
//! [`llm_local::SubprocessLlmEngine`] and the raw wire protocol.
//!
//! Marked `#[ignore]` for default test runs; build with `node scripts/system-helpers/build.mjs`
//! (or set `SYSTEM_LLM_HELPER`) and run with `--ignored`.

use std::env;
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

const HELPER_NAME: &str = "system-llm";
const HELPER_ENV: &str = "SYSTEM_LLM_HELPER";

fn require_helper_program() -> PathBuf {
    if let Some(raw) = env::var_os(HELPER_ENV) {
        assert!(!raw.is_empty(), "{HELPER_ENV} must not be empty");
        let path = PathBuf::from(raw);
        if path.is_file() {
            return path;
        }
        if path.is_relative() {
            let from_workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../..")
                .join(&path);
            if from_workspace.is_file() {
                return from_workspace;
            }
        }
        panic!(
            "{HELPER_ENV} does not point to an existing file: {}",
            path.display()
        );
    }

    if !cfg!(target_os = "macos") {
        panic!("system-llm helper is only built on macOS; set {HELPER_ENV} to run elsewhere");
    }
    let triple = match env::consts::ARCH {
        "aarch64" => "aarch64-apple-darwin",
        "x86_64" => "x86_64-apple-darwin",
        other => panic!("unsupported macOS architecture '{other}'"),
    };
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("target/installer")
        .join(format!("{HELPER_NAME}-{triple}"));
    assert!(
        path.is_file(),
        "helper binary not found at {}; run `node scripts/system-helpers/build.mjs` or set {HELPER_ENV}",
        path.display()
    );
    path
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
#[ignore = "requires compiled macOS system-llm helper (run `node scripts/system-helpers/build.mjs` or set SYSTEM_LLM_HELPER)"]
fn handshake_availability_and_completion_with_real_helper() {
    let program = require_helper_program();

    let config = LlmLocalConfig::bundled().expect("bundled llm-local config");
    let engine = SubprocessLlmEngine::new(
        ProviderId::new("system-llm"),
        LlmCaps::new(true, true),
        SubprocessCommand::new(program),
        config,
    )
    .expect("valid subprocess engine");

    let availability = engine
        .check_availability()
        .expect("handshake and availability check should succeed");
    eprintln!("system-llm availability: {availability:?}");

    match availability {
        Availability::Available => {
            let mut stream_req = LlmRequest::new(vec![
                LlmMessage::system("Repeat the user's sentence verbatim without adding anything."),
                LlmMessage::user("The quick brown fox jumps over the lazy dog."),
            ]);
            stream_req.stream = Some(true);
            stream_req.max_tokens = Some(64);

            let chunks = engine
                .complete(stream_req)
                .expect("streaming completion starts")
                .collect::<Result<Vec<_>, _>>()
                .expect("streaming completion finishes cleanly");

            let (last, deltas) = chunks
                .split_last()
                .expect("completion must emit a terminating final chunk");
            assert!(last.is_final, "last chunk must be marked final");
            assert!(
                last.delta.is_empty(),
                "final terminating chunk must carry an empty delta"
            );

            let mut text = String::new();
            for chunk in deltas {
                assert!(!chunk.is_final, "non-final chunk must not be marked final");
                assert_eq!(chunk.usage, None, "intermediate chunk must not carry usage");
                text.push_str(&chunk.delta);
            }
            assert!(
                !text.trim().is_empty(),
                "expected non-empty completion output from system-llm"
            );
            eprintln!(
                "system-llm streamed {} delta chunk(s), usage={:?}, text={text:?}",
                deltas.len(),
                last.usage
            );

            let mut single_req = LlmRequest::new(vec![
                LlmMessage::system("Repeat the user's text verbatim."),
                LlmMessage::user("Hello, world."),
            ]);
            single_req.stream = Some(false);
            single_req.temperature = Some(0.0);
            single_req.max_tokens = Some(32);

            let completion = engine
                .complete_text(single_req)
                .expect("non-streaming completion succeeds on reused helper");
            assert!(
                !completion.text.trim().is_empty(),
                "expected non-empty text from non-streaming completion"
            );
            eprintln!(
                "system-llm non-streaming reply: usage={:?}, text={:?}",
                completion.usage, completion.text
            );
        }
        Availability::Unavailable { reason, detail } => {
            eprintln!("system-llm unavailable on this host: reason={reason:?}, detail={detail:?}");

            let expected_kind = match reason {
                UnavailableReason::UnsupportedOsVersion
                | UnavailableReason::UnsupportedHardware
                | UnavailableReason::FeatureDisabled => ErrorKind::Unsupported,
                UnavailableReason::ModelNotReady => ErrorKind::ModelStore,
                UnavailableReason::Other => ErrorKind::LlmEngine,
            };
            let err = engine
                .complete_text(LlmRequest::new(vec![LlmMessage::user("Hello")]))
                .expect_err("completion must fail cleanly when model is unavailable");
            assert_eq!(err.kind, expected_kind, "unexpected error: {err}");

            let second = engine
                .check_availability()
                .expect("availability check should succeed on reused helper");
            assert_eq!(
                second,
                Availability::Unavailable { reason, detail },
                "reused helper must report consistent availability"
            );
        }
    }

    engine.shutdown();
}

#[test]
#[ignore = "requires compiled macOS system-llm helper (run `node scripts/system-helpers/build.mjs` or set SYSTEM_LLM_HELPER)"]
fn protocol_validation_version_mismatch_and_eof_exit_with_real_helper() {
    let program = require_helper_program();

    let mut child = Command::new(program)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("spawn system-llm helper");

    let mut stdin = child.stdin.take().expect("helper stdin");
    let stdout = child.stdout.take().expect("helper stdout");
    let mut reader = BufReader::new(stdout);

    send_raw(&mut stdin, r#"{"type":"checkAvailability"}"#);
    let reply = read_reply(&mut reader, false);
    assert!(
        matches!(reply, Reply::Error(ref err) if err.kind == "validation"),
        "expected validation error before handshake, got {reply:?}"
    );

    send_raw(
        &mut stdin,
        r#"{"type":"hello","protocolVersion":999,"futureFlag":true}"#,
    );
    let reply = read_reply(&mut reader, true);
    assert!(
        matches!(reply, Reply::Error(ref err) if err.kind == "unsupported" && err.retryable == Some(false)),
        "expected non-retryable unsupported error for version mismatch, got {reply:?}"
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
    let Reply::Availability(avail_reply) = reply else {
        panic!("expected availability reply after error recovery, got {reply:?}");
    };
    let status = avail_reply
        .into_availability()
        .expect("availability reply must satisfy protocol invariants");
    eprintln!("protocol test availability reply: {status:?}");

    drop(stdin);
    let exit_status = child.wait().expect("waiting for helper exit");
    assert!(
        exit_status.success(),
        "helper must exit cleanly with status 0 on EOF, got {exit_status}"
    );
}

#[cfg(unix)]
#[test]
#[ignore = "requires compiled macOS system-llm helper (run `node scripts/system-helpers/build.mjs` or set SYSTEM_LLM_HELPER)"]
fn helper_closes_inherited_file_descriptors_on_startup() {
    use std::time::Duration;

    let program = require_helper_program();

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

    let mut child = Command::new(program)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("spawn system-llm helper");

    // SAFETY: `probe_write` is owned by this test and closed once.
    unsafe {
        libc::close(probe_write);
    }

    let mut stdin = child.stdin.take().expect("helper stdin");
    let stdout = child.stdout.take().expect("helper stdout");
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
        "system-llm must still be alive before checking probe pipe EOF"
    );

    let timeout = Duration::from_secs(5);
    let timeout_ms = libc::c_int::try_from(timeout.as_millis()).unwrap_or(libc::c_int::MAX);
    let mut pfd = libc::pollfd {
        fd: probe_read,
        events: libc::POLLIN,
        revents: 0,
    };
    let eof_result = loop {
        // SAFETY: `pfd` is a valid single `pollfd`.
        let ready = unsafe { libc::poll(&raw mut pfd, 1, timeout_ms) };
        if ready < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            break Err(format!("poll failed: {err}"));
        }
        if ready == 0 {
            break Err(format!("timed out after {timeout:?} waiting for pipe EOF"));
        }
        let mut byte = [0u8; 1];
        // SAFETY: `probe_read` is valid and `byte` has length 1.
        let n = unsafe { libc::read(probe_read, byte.as_mut_ptr().cast(), byte.len()) };
        if n == 0 {
            break Ok(());
        }
        if n < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            break Err(format!("read failed: {err}"));
        }
        break Err(format!("unexpectedly read {n} byte(s) from probe pipe"));
    };
    // SAFETY: `probe_read` is owned by this test and closed once.
    unsafe {
        libc::close(probe_read);
    }
    if let Err(err) = eof_result {
        let _ = child.kill();
        let _ = child.wait();
        panic!("system-llm kept inherited pipe write end open while alive: {err}");
    }
    assert!(
        matches!(child.try_wait(), Ok(None)),
        "system-llm should still be running after closing inherited descriptors"
    );

    drop(stdin);
    let exit_status = child.wait().expect("waiting for helper exit");
    assert!(
        exit_status.success(),
        "helper must exit cleanly with status 0 on EOF, got {exit_status}"
    );
}
