//! Real-subprocess integration tests driving the compiled Swift `system-translate` helper through
//! [`llm_local::SubprocessTranslationEngine`] and the raw wire protocol.
//!
//! Marked `#[ignore]` for default test runs; build with `node scripts/system-helpers/build.mjs`
//! (or set `SYSTEM_TRANSLATE_HELPER`) and run with `--ignored`.

use std::env;
use std::io::{BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use dictation_api::LlmEngine;
use dictation_types::{
    ErrorKind, Language, LlmMessage, LlmRequest, ProviderId, TranslationRequest,
};
use llm_local::translate_wire::{
    HelloReply, PROTOCOL_VERSION, Reply, decode_handshake_reply, decode_reply, read_raw_line,
    split_reply_prefix,
};
use llm_local::{
    LanguagePairStatus, LlmLocalConfig, SubprocessCommand, SubprocessTranslationEngine,
    TranslationAvailability, TranslationUnavailableReason,
};

const HELPER_NAME: &str = "system-translate";
const HELPER_ENV: &str = "SYSTEM_TRANSLATE_HELPER";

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
        panic!("system-translate helper is only built on macOS; set {HELPER_ENV} to run elsewhere");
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
#[ignore = "requires compiled macOS system-translate helper (run `node scripts/system-helpers/build.mjs` or set SYSTEM_TRANSLATE_HELPER)"]
fn handshake_availability_language_pairs_and_translation_with_real_helper() {
    let program = require_helper_program();
    let config = LlmLocalConfig::bundled().expect("bundled llm-local config");
    let engine = SubprocessTranslationEngine::new(
        ProviderId::new("system-translate"),
        SubprocessCommand::new(program),
        config,
    )
    .expect("valid subprocess translation engine");

    let availability = engine
        .check_availability()
        .expect("handshake and availability check should succeed");
    eprintln!("system-translate availability: {availability:?}");

    let non_translation_err = engine
        .complete_text(LlmRequest::new(vec![LlmMessage::user("hello")]))
        .expect_err("system-translate must refuse non-translation chat requests");
    assert_eq!(non_translation_err.kind, ErrorKind::Unsupported);

    match availability {
        TranslationAvailability::Available {
            supported_languages,
        } => {
            assert!(
                !supported_languages.is_empty(),
                "available system translation must report at least one supported language"
            );
            let first_lang = Language::parse(&supported_languages[0]).unwrap();
            let second_lang = supported_languages
                .iter()
                .filter_map(|tag| Language::parse(tag).ok())
                .find(|lang| lang.canonical_primary() != first_lang.canonical_primary())
                .expect("expected at least two distinct supported languages");
            let unsupported_tag = ["fi", "sw", "eu", "is", "mt", "zu"]
                .into_iter()
                .find(|code| {
                    !supported_languages.iter().any(|tag| {
                        Language::parse(tag).is_ok_and(|lang| lang.canonical_primary() == *code)
                    })
                })
                .expect("expected at least one unsupported language code for test");
            let unsupported_lang = Language::parse(unsupported_tag).unwrap();

            let pairs = engine
                .check_language_pairs(
                    &[
                        first_lang.clone(),
                        second_lang.clone(),
                        unsupported_lang.clone(),
                    ],
                    &first_lang,
                )
                .expect("language pair query should succeed");
            assert_eq!(pairs.len(), 3);
            assert_eq!(pairs[0].status, LanguagePairStatus::SameLanguage);
            assert!(matches!(
                pairs[1].status,
                LanguagePairStatus::Installed | LanguagePairStatus::NotInstalled
            ));
            assert_eq!(pairs[2].status, LanguagePairStatus::Unsupported);

            let bad_target = engine
                .translate(&TranslationRequest {
                    text: "Hello".to_owned(),
                    source_language: Some(first_lang.clone()),
                    source_language_candidates: Vec::new(),
                    target_language: unsupported_lang.clone(),
                })
                .expect_err("unsupported target language must fail");
            assert_eq!(
                bad_target.kind,
                ErrorKind::SystemTranslationUnsupportedLanguage,
                "unexpected error: {bad_target}"
            );

            let bad_source = engine
                .translate(&TranslationRequest {
                    text: "Terve".to_owned(),
                    source_language: Some(unsupported_lang),
                    source_language_candidates: Vec::new(),
                    target_language: first_lang.clone(),
                })
                .expect_err("unsupported source language must fail");
            assert_eq!(
                bad_source.kind,
                ErrorKind::SystemTranslationUnsupportedLanguage,
                "unexpected error: {bad_source}"
            );

            let passthrough = engine
                .complete_text(
                    LlmRequest::new(vec![LlmMessage::user("ignored")]).with_translation(
                        TranslationRequest {
                            text: "Hello".to_owned(),
                            source_language: Some(first_lang.clone()),
                            source_language_candidates: Vec::new(),
                            target_language: first_lang.clone(),
                        },
                    ),
                )
                .expect("same supported language should pass through");
            assert_eq!(passthrough.text, "Hello");

            let pair_result = engine.translate(&TranslationRequest {
                text: "Hello".to_owned(),
                source_language: Some(second_lang),
                source_language_candidates: Vec::new(),
                target_language: first_lang,
            });
            match pairs[1].status {
                LanguagePairStatus::Installed => {
                    let translated = pair_result.expect("installed pair should translate");
                    assert!(!translated.text.trim().is_empty());
                }
                LanguagePairStatus::NotInstalled => {
                    let err = pair_result.expect_err("uninstalled pair must fail cleanly");
                    assert_eq!(
                        err.kind,
                        ErrorKind::SystemTranslationLanguagePackMissing,
                        "unexpected error: {err}"
                    );
                }
                other => panic!("unexpected pair status: {other:?}"),
            }
        }
        TranslationAvailability::Unavailable { reason, detail } => {
            eprintln!("system-translate unavailable: reason={reason:?}, detail={detail:?}");
            let expected = match reason {
                TranslationUnavailableReason::UnsupportedOsVersion => {
                    ErrorKind::SystemTranslationUnsupportedOsVersion
                }
                TranslationUnavailableReason::Other => {
                    ErrorKind::SystemTranslationUnsupportedLanguage
                }
            };
            let err = engine
                .translate(&TranslationRequest {
                    text: "Hello".to_owned(),
                    source_language: Some(Language::parse("en").unwrap()),
                    source_language_candidates: Vec::new(),
                    target_language: Language::parse("ja").unwrap(),
                })
                .expect_err("translate must fail when unavailable");
            assert_eq!(err.kind, expected, "unexpected error: {err}");
        }
    }

    engine.shutdown();
}

#[test]
#[ignore = "requires compiled macOS system-translate helper (run `node scripts/system-helpers/build.mjs` or set SYSTEM_TRANSLATE_HELPER)"]
fn protocol_validation_version_mismatch_and_eof_exit_with_real_helper() {
    let program = require_helper_program();

    let mut child = Command::new(program)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .expect("spawn system-translate helper");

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
        r#"{"type":"checkLanguagePairs","sourceLanguages":[],"targetLanguage":"en"}"#,
        r#"{"type":"checkLanguagePairs","sourceLanguages":["en"],"targetLanguage":"bad!tag"}"#,
        r#"{"type":"checkLanguagePairs","sourceLanguages":["en"],"targetLanguage":"ja","extra":1}"#,
        r#"{"type":"translate","text":"   ","targetLanguage":"en"}"#,
        r#"{"type":"translate","text":"hello","targetLanguage":"123"}"#,
        r#"{"type":"translate","text":"hello","sourceLanguage":"!","targetLanguage":"en"}"#,
        r#"{"type":"translate","text":"hello","targetLanguage":"en","extra":1}"#,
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
#[ignore = "requires compiled macOS system-translate helper (run `node scripts/system-helpers/build.mjs` or set SYSTEM_TRANSLATE_HELPER)"]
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
        .expect("spawn system-translate helper");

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
        "system-translate must still be alive before checking probe pipe EOF"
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
        panic!("system-translate kept inherited pipe write end open while alive: {err}");
    }
    assert!(
        matches!(child.try_wait(), Ok(None)),
        "system-translate should still be running after closing inherited descriptors"
    );

    drop(stdin);
    let exit_status = child.wait().expect("waiting for helper exit");
    assert!(
        exit_status.success(),
        "helper must exit cleanly with status 0 on EOF, got {exit_status}"
    );
}
