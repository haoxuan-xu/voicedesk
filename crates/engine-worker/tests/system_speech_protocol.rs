//! Protocol tests driving the compiled Swift `system-speech` helper through `WorkerBackend`
//! and `wire.rs` without requiring recorded audio files.
//!
//! Marked `#[ignore]` for default test runs; build with `node scripts/system-helpers/build.mjs`
//! (or set `SYSTEM_SPEECH_WORKER`) and run with `--ignored`.

use std::env;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;

use asr_local::{BackendSpec, ModelBackend, RecognitionTuning};
use dictation_types::{
    AppResult, AsrOptions, CancelToken, ErrorKind, Language, Languages, ModelDescriptor, ModelId,
    ModelKind, PlatformTarget, ProviderId,
};
use engine_worker::{
    SystemSpeechAssetState, WorkerBackend, WorkerCommand, query_system_speech_assets,
};

const ENGINE_ID: &str = "system-speech";
const HELPER_NAME: &str = "system-speech";
const WORKER_ENV: &str = "SYSTEM_SPEECH_WORKER";

struct StubSystemSpeechBackend;

impl BackendSpec for StubSystemSpeechBackend {
    fn engine_id(&self) -> ProviderId {
        ProviderId::new(ENGINE_ID)
    }

    fn check(&self, _model: &ModelDescriptor) -> AppResult<()> {
        Ok(())
    }
}

fn require_helper_program() -> PathBuf {
    if let Some(explicit) = env::var_os(WORKER_ENV) {
        let path = PathBuf::from(explicit);
        assert!(
            path.is_file(),
            "{WORKER_ENV} does not point to an existing file ({})",
            path.display()
        );
        return path;
    }

    if !cfg!(target_os = "macos") {
        panic!("system-speech helper is only built on macOS; set {WORKER_ENV} to run elsewhere");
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
        "helper binary not found at {}; run `node scripts/system-helpers/build.mjs`",
        path.display()
    );
    path
}

fn worker_backend(program: PathBuf) -> WorkerBackend {
    WorkerBackend::new(
        Arc::new(StubSystemSpeechBackend),
        WorkerCommand::new(program),
    )
}

fn tuning() -> RecognitionTuning {
    RecognitionTuning {
        thread_share: 0.5,
        execution_providers: std::collections::BTreeMap::from([(
            ENGINE_ID.to_owned(),
            "system".to_owned(),
        )]),
        load_timeout_ms: 60_000,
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

#[test]
#[ignore = "requires compiled macOS system-speech helper (run `node scripts/system-helpers/build.mjs` or set SYSTEM_SPEECH_WORKER)"]
fn load_rejects_missing_and_invalid_locale_mappings() {
    let program = require_helper_program();
    let backend = worker_backend(program);

    let missing = system_model(
        "sys-missing-map",
        &["is"],
        &[("sampleRateHz", "16000"), ("languageMixing", "one")],
    );
    let err = backend
        .load(&missing, Path::new(""), &tuning(), &CancelToken::new())
        .err()
        .expect("missing locale mappings must fail");
    assert_eq!(err.kind, ErrorKind::Validation, "{err}");

    let invalid = system_model(
        "sys-invalid-map",
        &["is"],
        &[
            ("sampleRateHz", "16000"),
            ("languageMixing", "one"),
            ("locale.123", "is_IS"),
        ],
    );
    let err = backend
        .load(&invalid, Path::new(""), &tuning(), &CancelToken::new())
        .err()
        .expect("invalid locale tag must fail");
    assert_eq!(err.kind, ErrorKind::Validation, "{err}");
}

#[test]
#[ignore = "requires compiled macOS system-speech helper (run `node scripts/system-helpers/build.mjs` or set SYSTEM_SPEECH_WORKER)"]
fn load_rejects_unsupported_system_locale() {
    let program = require_helper_program();
    let backend = worker_backend(program);
    let model = system_model(
        "sys-unsupported-locale",
        &["xx"],
        &[
            ("sampleRateHz", "16000"),
            ("languageMixing", "one"),
            ("locale.xx", "xx_ZZ"),
        ],
    );
    let err = backend
        .load(&model, Path::new(""), &tuning(), &CancelToken::new())
        .err()
        .expect("unsupported system locale must fail");
    assert_eq!(err.kind, ErrorKind::UnsupportedLanguage, "{err}");
}

#[test]
#[ignore = "requires compiled macOS system-speech helper (run `node scripts/system-helpers/build.mjs` or set SYSTEM_SPEECH_WORKER)"]
fn recognise_uses_first_language_and_checks_its_mapping_and_asset_presence() {
    let program = require_helper_program();
    let asset_tuning = tuning().system_speech_assets;
    let probe_locales = [
        "zh_CN", "en_US", "zh_TW", "en_GB", "de_DE", "ja_JP", "ko_KR", "fr_FR",
    ]
    .map(str::to_owned);
    let status = query_system_speech_assets(
        &WorkerCommand::new(program.clone()),
        &probe_locales,
        1_000,
        &asset_tuning,
    )
    .expect("live asset status query succeeds");

    let backend = worker_backend(program);
    let model = system_model(
        "sys-first-only-entry",
        &[
            "is", "ta", "zh-CN", "zh-TW", "en-US", "en-GB", "de-DE", "ja-JP", "ko-KR", "fr-FR",
        ],
        &[
            ("sampleRateHz", "16000"),
            ("languageMixing", "first-only"),
            ("locale.is", "is_IS"),
            ("locale.ta", "ta_IN"),
            ("locale.zh-CN", "zh_CN"),
            ("locale.zh-TW", "zh_TW"),
            ("locale.en-US", "en_US"),
            ("locale.en-GB", "en_GB"),
            ("locale.de-DE", "de_DE"),
            ("locale.ja-JP", "ja_JP"),
            ("locale.ko-KR", "ko_KR"),
            ("locale.fr-FR", "fr_FR"),
        ],
    );

    let loaded = backend
        .load(&model, Path::new(""), &tuning(), &CancelToken::new())
        .expect("multi-language entry loads system session");

    let silence = vec![0.0f32; 1_600];

    for unmapped_spec in ["sw", "sw+zh-CN"] {
        let unmapped = AsrOptions::new(Languages::parse(unmapped_spec).unwrap());
        let err = loaded
            .recognise(&silence, 16_000, &unmapped, &CancelToken::new())
            .expect_err("unmapped first language must be refused");
        assert_eq!(
            err.kind,
            ErrorKind::UnsupportedLanguage,
            "{unmapped_spec}: {err}"
        );
    }

    let unsupported_pair = AsrOptions::new(Languages::parse("is+ta").unwrap());
    let err = loaded
        .recognise(&silence, 16_000, &unsupported_pair, &CancelToken::new())
        .expect_err("unsupported first OS locale must fail");
    assert_eq!(err.kind, ErrorKind::UnsupportedLanguage, "{err}");

    let installed_tags: Vec<String> = status
        .locales
        .iter()
        .filter(|entry| entry.state == SystemSpeechAssetState::Installed)
        .map(|entry| entry.locale.replace('_', "-"))
        .collect();
    if let Some(installed_one) = installed_tags.first() {
        let with_unmapped_second = AsrOptions::new(
            Languages::parse(&format!("{installed_one}+sw")).expect("valid languages"),
        );
        loaded
            .recognise(&[], 16_000, &with_unmapped_second, &CancelToken::new())
            .unwrap_or_else(|err| {
                panic!("mapped first language with unmapped second must succeed: {err}")
            });
    }

    if installed_tags.len() >= 2 {
        let combo = format!("{}+{}", installed_tags[0], installed_tags[1]);
        let multi = AsrOptions::new(Languages::parse(&combo).unwrap());
        loaded
            .recognise(&[], 16_000, &multi, &CancelToken::new())
            .unwrap_or_else(|err| panic!("multi-language empty audio failed for {combo}: {err}"));

        let mut streaming_opts = multi;
        streaming_opts.streaming = true;
        let mut session = loaded
            .start_session(16_000, &streaming_opts, 50, &CancelToken::new())
            .unwrap_or_else(|err| {
                panic!("multi-language streaming start failed for {combo}: {err}")
            });
        let segments = session
            .finish()
            .expect("empty multi-language streaming finish");
        assert!(segments.is_empty(), "empty audio must produce no segments");
    }

    let downloadable_tags: Vec<String> = status
        .locales
        .iter()
        .filter(|entry| entry.state == SystemSpeechAssetState::Downloadable)
        .map(|entry| entry.locale.replace('_', "-"))
        .collect();
    if let (Some(installed_one), Some(missing_one)) =
        (installed_tags.first(), downloadable_tags.first())
    {
        let installed_first = format!("{installed_one}+{missing_one}");
        let opts = AsrOptions::new(Languages::parse(&installed_first).unwrap());
        loaded
            .recognise(&[], 16_000, &opts, &CancelToken::new())
            .unwrap_or_else(|err| {
                panic!("installed first locale must succeed ({installed_first}): {err}")
            });

        let mut stream_opts = opts;
        stream_opts.streaming = true;
        let mut session = loaded
            .start_session(16_000, &stream_opts, 50, &CancelToken::new())
            .unwrap_or_else(|err| {
                panic!("installed first locale streaming must start ({installed_first}): {err}")
            });
        assert!(
            session
                .finish()
                .expect("empty installed-first finish")
                .is_empty()
        );

        let missing_first = format!("{missing_one}+{installed_one}");
        let missing_opts = AsrOptions::new(Languages::parse(&missing_first).unwrap());
        let err = loaded
            .recognise(&silence, 16_000, &missing_opts, &CancelToken::new())
            .expect_err("uninstalled first locale must fail even if second is installed");
        assert_eq!(
            err.kind,
            ErrorKind::SystemSpeechAssetMissing,
            "{missing_first}: {err}"
        );

        let mut missing_stream = missing_opts;
        missing_stream.streaming = true;
        let err = loaded
            .start_session(16_000, &missing_stream, 50, &CancelToken::new())
            .err()
            .expect("uninstalled first locale streaming must fail even if second is installed");
        assert_eq!(
            err.kind,
            ErrorKind::SystemSpeechAssetMissing,
            "{missing_first}: {err}"
        );
    }

    if !downloadable_tags.is_empty() {
        let all_missing_spec = downloadable_tags.join("+");
        let all_missing_opts = AsrOptions::new(Languages::parse(&all_missing_spec).unwrap());
        let err = loaded
            .recognise(&silence, 16_000, &all_missing_opts, &CancelToken::new())
            .expect_err("all-missing locales must fail");
        assert_eq!(
            err.kind,
            ErrorKind::SystemSpeechAssetMissing,
            "{all_missing_spec}: {err}"
        );

        let mut all_missing_stream = all_missing_opts;
        all_missing_stream.streaming = true;
        let err = loaded
            .start_session(16_000, &all_missing_stream, 50, &CancelToken::new())
            .err()
            .expect("all-missing streaming must fail");
        assert_eq!(
            err.kind,
            ErrorKind::SystemSpeechAssetMissing,
            "{all_missing_spec}: {err}"
        );
    }
}

#[test]
#[ignore = "requires compiled macOS system-speech helper (run `node scripts/system-helpers/build.mjs` or set SYSTEM_SPEECH_WORKER)"]
fn swift_helper_strictly_rejects_unknown_asset_request_keys() {
    let program = require_helper_program();

    let malformed_lines = [
        r#"{"assetStatus":{"locales":["en_US"],"workerParentCheckMs":1000,"extra":1}}"#,
        r#"{"installAsset":{"locale":"ja_JP","workerParentCheckMs":1000,"progressPollMs":250,"zeroProgressIndeterminateMs":2000,"extra":true}}"#,
        r#"{"installAsset":{"locale":"ja_JP","workerParentCheckMs":1000,"progressPollMs":250}}"#,
        r#"{"installAsset":{"locale":"ja_JP","workerParentCheckMs":1000}}"#,
        r#"{"releaseAsset":{"locale":"zh_TW","workerParentCheckMs":1000,"extra":"x"}}"#,
        r#""unknownAssetCommand""#,
    ];

    for line in malformed_lines {
        let mut child = Command::new(&program)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn system-speech helper");
        writeln!(child.stdin.take().unwrap(), "{line}").expect("write malformed line");
        let output = child.wait_with_output().expect("wait helper");
        assert!(!output.status.success(), "must reject {line}");
    }
}

#[test]
#[ignore = "requires compiled macOS system-speech helper (run `node scripts/system-helpers/build.mjs` or set SYSTEM_SPEECH_WORKER)"]
fn query_system_speech_assets_reports_live_host_status_without_downloading() {
    let program = require_helper_program();

    let locales = ["en_US", "ja_JP", "xx_ZZ"].map(str::to_owned);
    let asset_tuning = tuning().system_speech_assets;
    let status =
        query_system_speech_assets(&WorkerCommand::new(program), &locales, 1_000, &asset_tuning)
            .expect("live asset status query succeeds");

    assert_eq!(status.locales.len(), 3);
    assert_eq!(status.locales[2].locale, "xx_ZZ");
    assert_eq!(status.locales[2].resolved_locale, None);
    assert_eq!(status.locales[2].state, SystemSpeechAssetState::Unsupported);

    if status.available {
        assert!(status.max_reserved_locales > 0);
        assert!(status.locales[0].resolved_locale.is_some());
        assert_ne!(status.locales[0].state, SystemSpeechAssetState::Unsupported);
        assert!(status.locales[1].resolved_locale.is_some());
    }
}
