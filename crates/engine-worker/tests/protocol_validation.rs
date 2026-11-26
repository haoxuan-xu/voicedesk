//! Cross-platform protocol validation tests that run in every default `cargo test` run without
//! requiring audio recordings or macOS Swift helper binaries.
//!
//! Launches this test binary itself as a fake protocol helper controlled by
//! `FAKE_PROTOCOL_HELPER_MODE` when verifying `WorkerBackend` error-kind pass-through and reply
//! validation, and drives the real `engine-worker` binary directly for malformed request checks.

use std::collections::BTreeMap;
use std::env;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::panic::catch_unwind;
use std::path::Path;
use std::process::{Command, ExitCode, Stdio, exit};
use std::sync::Arc;

use asr_local::{BackendSpec, ModelBackend, RecognitionTuning, SystemSpeechSpec};
use dictation_types::{
    AppResult, AsrOptions, CancelToken, ErrorKind, Language, Languages, ModelDescriptor, ModelId,
    ModelKind, PlatformTarget, ProviderId,
};
use engine_worker::{
    WorkerBackend, WorkerCommand, minimum_system_helper_macos_version,
    query_system_speech_assets_for_macos_version,
};
use serde_json::{Value, json};

const ENGINE_ID: &str = "system-speech";
const WORKER_BIN: &str = env!("CARGO_BIN_EXE_engine-worker");
const MODE_ENV: &str = "FAKE_PROTOCOL_HELPER_MODE";
const REPLY_MARK: &str = "engine-worker-reply ";

struct StubSystemSpeechSpec;

impl BackendSpec for StubSystemSpeechSpec {
    fn engine_id(&self) -> ProviderId {
        ProviderId::new(ENGINE_ID)
    }

    fn check(&self, _model: &ModelDescriptor) -> AppResult<()> {
        Ok(())
    }
}

fn write_raw_reply(payload: &str) {
    let mut out = io::stdout().lock();
    writeln!(out, "{REPLY_MARK}{payload}").expect("write reply");
    out.flush().expect("flush reply");
}

fn write_reply(value: &Value) {
    write_raw_reply(&value.to_string());
}

fn write_failed(kind: &str, message: &str) {
    write_reply(&json!({ "failed": { "kind": kind, "message": message, "retryable": false } }));
}

fn discard_samples(reader: &mut impl Read, samples: usize) {
    let mut remaining = samples.saturating_mul(std::mem::size_of::<f32>());
    let mut scratch = [0u8; 4096];
    while remaining > 0 {
        let to_read = remaining.min(scratch.len());
        reader
            .read_exact(&mut scratch[..to_read])
            .expect("read sample bytes");
        remaining -= to_read;
    }
}

fn run_fake_helper(mode: &str) -> ExitCode {
    let stdin = io::stdin();
    let mut reader = BufReader::new(stdin.lock());
    let mut line = String::new();

    loop {
        line.clear();
        if reader.read_line(&mut line).unwrap_or(0) == 0 {
            return ExitCode::SUCCESS;
        }
        let req: Value = serde_json::from_str(line.trim()).expect("valid request JSON");

        match mode {
            "language-errors" => {
                if let Some(load) = req.get("load") {
                    match load["model"]["id"].as_str().unwrap_or_default() {
                        "sys-unsupported-locale" => {
                            write_failed("unsupported-language", "locale xx_ZZ is unsupported")
                        }
                        "sys-uninstalled-locale" => write_failed(
                            "system-speech-asset-missing",
                            "locale asset not installed",
                        ),
                        _ => write_reply(&json!("loaded")),
                    }
                } else if let Some(rec) = req.get("recognise") {
                    let samples = rec["samples"].as_u64().unwrap_or(0) as usize;
                    discard_samples(&mut reader, samples);
                    let langs = rec["languages"].as_str().unwrap_or_default();
                    match langs {
                        "is+ta" => write_failed(
                            "unsupported-language-combination",
                            "multiple languages refused",
                        ),
                        "sw" => write_failed("unsupported-language", "unmapped language refused"),
                        "zh-CN+zh-TW" | "de-DE+de-AT" => write_failed(
                            "unsupported-language-variants",
                            "multiple regional variants refused",
                        ),
                        _ => write_reply(&json!({ "text": format!("ok:{langs}") })),
                    }
                } else if let Some(start) = req.get("startSession") {
                    match start["languages"].as_str().unwrap_or_default() {
                        "zh-CN+zh-TW" | "de-DE+de-AT" => write_failed(
                            "unsupported-language-variants",
                            "multiple regional variants refused in streaming",
                        ),
                        _ => write_reply(&json!("sessionStarted")),
                    }
                } else {
                    write_failed("validation", "unexpected request in fake helper");
                }
            }
            "unknown-reply-key" => {
                if req.get("load").is_some() {
                    write_reply(&json!("loaded"));
                } else if let Some(rec) = req.get("recognise") {
                    let samples = rec["samples"].as_u64().unwrap_or(0) as usize;
                    discard_samples(&mut reader, samples);
                    write_raw_reply(r#"{"text":"ok","extraField":1}"#);
                } else if req.get("startSession").is_some() {
                    write_reply(&json!("sessionStarted"));
                } else if let Some(push) = req.get("pushAudio") {
                    let samples = push["samples"].as_u64().unwrap_or(0) as usize;
                    discard_samples(&mut reader, samples);
                    write_raw_reply(
                        r#"{"partial":{"stableSegments":[],"pending":"hi","extraField":1}}"#,
                    );
                } else if req.as_str() == Some("finishSession") {
                    write_reply(&json!({ "sessionFinished": ["ok"] }));
                } else if req.get("assetStatus").is_some() {
                    write_raw_reply(
                        r#"{"assetStatus":{"available":true,"maxReservedLocales":5,"reservedLocales":[],"locales":[],"extraField":1}}"#,
                    );
                } else {
                    return ExitCode::FAILURE;
                }
            }
            other => {
                eprintln!("unknown fake protocol helper mode: {other}");
                return ExitCode::FAILURE;
            }
        }
    }
}

fn self_command() -> WorkerCommand {
    WorkerCommand::new(env::current_exe().expect("current test binary"))
}

fn with_mode<T>(mode: &str, run: impl FnOnce() -> T) -> T {
    // SAFETY: `harness = false` runs every test sequentially on one thread in this binary.
    unsafe { env::set_var(MODE_ENV, mode) };
    let out = run();
    // SAFETY: same single-threaded test harness guarantee.
    unsafe { env::remove_var(MODE_ENV) };
    out
}

fn tuning() -> RecognitionTuning {
    RecognitionTuning {
        thread_share: 0.5,
        execution_providers: BTreeMap::from([(ENGINE_ID.to_owned(), "system".to_owned())]),
        load_timeout_ms: 10_000,
        worker_parent_check_ms: 1_000,
        ..RecognitionTuning::bundled().expect("bundled config loads")
    }
}

fn system_model(id: &str, languages: &[&str], settings: &[(&str, &str)]) -> ModelDescriptor {
    let model = ModelDescriptor {
        id: ModelId::new(id),
        name: format!("System speech {id}"),
        kind: ModelKind::Asr,
        engine: ProviderId::new(ENGINE_ID),
        group: None,
        license: None,
        capabilities: Vec::new(),
        recommended_for: Vec::new(),
        files: Vec::new(),
        provided_by_system: true,
        runs_in_cloud: false,
        named_paths: Vec::new(),
        engine_settings: settings
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect(),
        supported_platforms: vec![PlatformTarget::MacosArm64, PlatformTarget::MacosX64],
        supported_languages: languages
            .iter()
            .map(|code| Language::parse(code).expect("valid test language tag"))
            .collect(),
    };
    model.validate().expect("valid test model descriptor");
    model
}

fn test_system_speech_spec_rejects_missing_and_invalid_locale_mappings() {
    let backend = WorkerBackend::new(Arc::new(SystemSpeechSpec::new()), self_command());

    for (id, settings) in [
        (
            "sys-missing-map",
            &[("sampleRateHz", "16000"), ("languageMixing", "one")][..],
        ),
        (
            "sys-invalid-map",
            &[
                ("sampleRateHz", "16000"),
                ("languageMixing", "one"),
                ("locale.123", "is_IS"),
            ][..],
        ),
    ] {
        let model = system_model(id, &["is"], settings);
        let err = backend
            .check(&model)
            .expect_err("invalid mapping must fail");
        assert_eq!(err.kind, ErrorKind::Validation, "{id}: {err}");
    }
}

fn test_worker_backend_preserves_language_and_asset_error_kinds_over_wire() {
    with_mode("language-errors", || {
        let min = minimum_system_helper_macos_version();
        let backend = WorkerBackend::new(Arc::new(StubSystemSpeechSpec), self_command())
            .with_host_macos_version(Some(min));

        for (id, lang, key, locale, expected) in [
            (
                "sys-unsupported-locale",
                "xx",
                "locale.xx",
                "xx_ZZ",
                ErrorKind::UnsupportedLanguage,
            ),
            (
                "sys-uninstalled-locale",
                "ja",
                "locale.ja",
                "ja_JP",
                ErrorKind::SystemSpeechAssetMissing,
            ),
        ] {
            let model = system_model(
                id,
                &[lang],
                &[
                    ("sampleRateHz", "16000"),
                    ("languageMixing", "one"),
                    (key, locale),
                ],
            );
            let err = backend
                .load(&model, Path::new(""), &tuning(), &CancelToken::new())
                .err()
                .expect("load error expected");
            assert_eq!(err.kind, expected, "{id}: {err}");
        }

        let model = system_model(
            "sys-multi-entry",
            &["is", "ta", "zh-CN", "zh-TW", "de-DE", "de-AT"],
            &[
                ("sampleRateHz", "16000"),
                ("languageMixing", "one"),
                ("locale.is", "is_IS"),
                ("locale.ta", "ta_IN"),
                ("locale.zh-CN", "zh_CN"),
                ("locale.zh-TW", "zh_TW"),
                ("locale.de-DE", "de_DE"),
                ("locale.de-AT", "de_AT"),
            ],
        );
        let loaded = backend
            .load(&model, Path::new(""), &tuning(), &CancelToken::new())
            .expect("valid model loads");

        let silence = vec![0.0f32; 160];
        for (langs, expected) in [
            ("is+ta", ErrorKind::UnsupportedLanguageCombination),
            ("sw", ErrorKind::UnsupportedLanguage),
        ] {
            let opts = AsrOptions::new(Languages::parse(langs).unwrap());
            let err = loaded
                .recognise(&silence, 16_000, &opts, &CancelToken::new())
                .expect_err("expected language rejection");
            assert_eq!(err.kind, expected, "{langs}: {err}");
        }

        for pair in ["zh-CN+zh-TW", "de-DE+de-AT"] {
            let variants = AsrOptions::new(Languages::parse(pair).unwrap());
            let err = loaded
                .recognise(&silence, 16_000, &variants, &CancelToken::new())
                .expect_err("multiple variants must fail");
            assert_eq!(
                err.kind,
                ErrorKind::UnsupportedLanguageVariants,
                "{pair}: {err}"
            );

            let mut streaming_opts = variants;
            streaming_opts.streaming = true;
            let err = loaded
                .start_session(16_000, &streaming_opts, 50, &CancelToken::new())
                .err()
                .expect("streaming multiple variants must fail");
            assert_eq!(
                err.kind,
                ErrorKind::UnsupportedLanguageVariants,
                "{pair}: {err}"
            );
        }

        let valid = AsrOptions::new(Languages::parse("is").unwrap());
        let text = loaded
            .recognise(&silence, 16_000, &valid, &CancelToken::new())
            .expect("worker remains healthy after error replies");
        assert_eq!(text, "ok:is");
    });
}

fn test_engine_worker_binary_strictly_rejects_unknown_asset_and_streaming_keys() {
    let cases = [
        (
            r#"{"assetStatus":{"locales":["en_US"],"workerParentCheckMs":1000,"extra":1}}"#,
            true,
        ),
        (
            r#"{"installAsset":{"locale":"ja_JP","workerParentCheckMs":1000,"progressPollMs":250,"zeroProgressIndeterminateMs":2000,"extra":true}}"#,
            true,
        ),
        (
            r#"{"installAsset":{"locale":"ja_JP","workerParentCheckMs":1000,"progressPollMs":250}}"#,
            false,
        ),
        (
            r#"{"installAsset":{"locale":"ja_JP","workerParentCheckMs":1000}}"#,
            false,
        ),
        (
            r#"{"releaseAsset":{"locale":"zh_TW","workerParentCheckMs":1000,"extra":"x"}}"#,
            true,
        ),
        (r#""unknownAssetCommand""#, false),
        (
            r#"{"startSession":{"sampleRateHz":16000,"languages":"en","hotwords":[],"partialMinIntervalMs":100,"extra":1}}"#,
            true,
        ),
        (r#"{"pushAudio":{"samples":0,"extra":true}}"#, true),
        (r#""unknownSessionCommand""#, false),
        (r#"{"unknownTopLevel":{}}"#, false),
    ];

    for (line, expect_unknown_field) in cases {
        let mut child = Command::new(WORKER_BIN)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn engine-worker binary");
        writeln!(child.stdin.take().expect("worker stdin"), "{line}").expect("write malformed");
        let output = child.wait_with_output().expect("wait engine-worker");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            !output.status.success(),
            "{line}: status={}, stderr={stderr}",
            output.status
        );
        assert!(
            !stdout.contains(REPLY_MARK),
            "{line}: unexpected reply: {stdout}"
        );
        assert!(
            stderr.contains("message not understood"),
            "{line}: stderr={stderr}"
        );
        if expect_unknown_field {
            assert!(stderr.contains("unknown field"), "{line}: stderr={stderr}");
        }
    }
}

fn test_worker_backend_rejects_malformed_or_unknown_key_replies_from_helper() {
    with_mode("unknown-reply-key", || {
        let model = system_model(
            "sys-bad-reply",
            &["is"],
            &[
                ("sampleRateHz", "16000"),
                ("languageMixing", "one"),
                ("supportsStreaming", "true"),
                ("locale.is", "is_IS"),
            ],
        );
        let silence = vec![0.0f32; 160];

        let min = minimum_system_helper_macos_version();
        let opts = AsrOptions::new(Languages::parse("is").unwrap());
        let batch_loaded = WorkerBackend::new(Arc::new(StubSystemSpeechSpec), self_command())
            .with_host_macos_version(Some(min))
            .load(&model, Path::new(""), &tuning(), &CancelToken::new())
            .expect("valid loaded reply succeeds");
        let err = batch_loaded
            .recognise(&silence, 16_000, &opts, &CancelToken::new())
            .expect_err("text reply with extra key must be rejected");
        assert_eq!(err.kind, ErrorKind::AsrEngine, "{err}");
        assert!(err.message.contains("message not understood"), "{err}");

        let stream_loaded = WorkerBackend::new(Arc::new(StubSystemSpeechSpec), self_command())
            .with_host_macos_version(Some(min))
            .load(&model, Path::new(""), &tuning(), &CancelToken::new())
            .expect("valid loaded reply succeeds");
        let mut streaming_opts = opts;
        streaming_opts.streaming = true;
        let mut session = stream_loaded
            .start_session(16_000, &streaming_opts, 50, &CancelToken::new())
            .expect("valid sessionStarted reply succeeds");
        let err = match session.push_audio(&silence) {
            Err(err) => err,
            Ok(_) => session
                .finish()
                .expect_err("partial reply with extra field must fail the streaming session"),
        };
        assert_eq!(err.kind, ErrorKind::AsrEngine, "{err}");
        assert!(
            err.message.contains("message not understood") && err.message.contains("unknown field"),
            "{err}"
        );

        let asset_tuning = tuning().system_speech_assets;
        let err = query_system_speech_assets_for_macos_version(
            &self_command(),
            &["en_US".to_owned()],
            1_000,
            &asset_tuning,
            Some(min),
        )
        .expect_err("assetStatus reply with extra field must be rejected");
        assert!(
            err.message.contains("message not understood") && err.message.contains("unknown field"),
            "{err}"
        );
    });
}

fn main() {
    if let Ok(mode) = env::var(MODE_ENV) {
        exit(if run_fake_helper(&mode) == ExitCode::SUCCESS {
            0
        } else {
            1
        });
    }
    let args: Vec<String> = env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--ignored") {
        println!("0 passed, 0 failed");
        return;
    }
    let filter = args.iter().find(|arg| !arg.starts_with('-'));
    let tests: &[(&str, fn())] = &[
        (
            "test_system_speech_spec_rejects_missing_and_invalid_locale_mappings",
            test_system_speech_spec_rejects_missing_and_invalid_locale_mappings,
        ),
        (
            "test_worker_backend_preserves_language_and_asset_error_kinds_over_wire",
            test_worker_backend_preserves_language_and_asset_error_kinds_over_wire,
        ),
        (
            "test_engine_worker_binary_strictly_rejects_unknown_asset_and_streaming_keys",
            test_engine_worker_binary_strictly_rejects_unknown_asset_and_streaming_keys,
        ),
        (
            "test_worker_backend_rejects_malformed_or_unknown_key_replies_from_helper",
            test_worker_backend_rejects_malformed_or_unknown_key_replies_from_helper,
        ),
    ];
    let (mut passed, mut failed) = (0usize, 0usize);
    for (name, run) in tests {
        if filter.is_some_and(|f| !name.contains(f.as_str())) {
            continue;
        }
        match catch_unwind(*run) {
            Ok(()) => {
                println!("test {name} ... ok");
                passed += 1;
            }
            Err(_) => {
                println!("test {name} ... FAILED");
                failed += 1;
            }
        }
    }
    println!("{passed} passed, {failed} failed");
    if failed > 0 {
        exit(1);
    }
}
