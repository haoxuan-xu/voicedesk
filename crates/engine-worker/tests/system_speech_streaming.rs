//! Streaming protocol tests driving the compiled macOS Swift `system-speech` helper without
//! requiring recorded audio files.
//!
//! Marked `#[ignore]` for default test runs; build with `node scripts/system-helpers/build.mjs`
//! (or set `SYSTEM_SPEECH_WORKER`) and run with `--ignored`.

use std::env;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;

use asr_local::{BackendSpec, LocalAsrEngine, RecognitionTuning};
use dictation_api::fakes::{FakeClock, FakeModelStore};
use dictation_api::{AsrEngine, ModelStore};
use dictation_types::{
    AppResult, AsrOptions, ErrorKind, Language, Languages, ModelDescriptor, ModelId, ModelKind,
    PlatformTarget, ProviderId,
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

fn build_engine(program: PathBuf, model: ModelDescriptor, min_interval_ms: u64) -> LocalAsrEngine {
    let store = Arc::new(FakeModelStore::new(vec![model.clone()]));
    store
        .import_local(&model.id, Path::new(""))
        .expect("mark test model installed");
    let backend = Arc::new(WorkerBackend::new(
        Arc::new(StubSystemSpeechBackend),
        WorkerCommand::new(program),
    ));
    let mut tuning = RecognitionTuning::bundled().expect("bundled config loads");
    tuning
        .execution_providers
        .insert(ENGINE_ID.to_owned(), "system".to_owned());
    tuning.partial_min_interval_ms = min_interval_ms;
    LocalAsrEngine::new(
        backend,
        store,
        Arc::new(FakeClock::new(1_000_000)),
        model,
        tuning,
    )
    .expect("local engine builds")
}

#[test]
#[ignore = "requires compiled macOS system-speech helper (run `node scripts/system-helpers/build.mjs` or set SYSTEM_SPEECH_WORKER)"]
fn swift_helper_strictly_rejects_unknown_streaming_keys_and_unit_tags() {
    let program = require_helper_program();

    let malformed_lines = [
        r#"{"startSession":{"sampleRateHz":16000,"languages":"en","hotwords":[],"partialMinIntervalMs":100,"extra":1}}"#,
        r#"{"pushAudio":{"samples":0,"extra":true}}"#,
        r#""unknownSessionCommand""#,
        r#"{"unknownTopLevel":{}}"#,
        r#"{"startSession":{"sampleRateHz":16000,"languages":"en","hotwords":[],"partialMinIntervalMs":100},"pushAudio":{"samples":0}}"#,
    ];

    for line in malformed_lines {
        let mut child = Command::new(&program)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn system-speech helper");
        {
            let mut stdin = child.stdin.take().expect("stdin pipe");
            writeln!(stdin, "{line}").expect("write malformed line");
        }
        let output = child.wait_with_output().expect("wait helper");
        assert!(
            !output.status.success(),
            "helper must reject malformed line {line}; stdout={}, stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
#[ignore = "requires compiled macOS system-speech helper (run `node scripts/system-helpers/build.mjs` or set SYSTEM_SPEECH_WORKER)"]
fn swift_helper_streaming_session_accepts_multiple_languages_and_rejects_unmapped() {
    let program = require_helper_program();
    let asset_tuning = RecognitionTuning::bundled()
        .expect("bundled config loads")
        .system_speech_assets;
    let probe_locales = ["zh_CN", "en_US", "zh_TW", "en_GB", "de_DE", "ja_JP"].map(str::to_owned);
    let status = query_system_speech_assets(
        &WorkerCommand::new(program.clone()),
        &probe_locales,
        1_000,
        &asset_tuning,
    )
    .expect("live asset status query succeeds");

    let model = system_model(
        "sys-stream-validation",
        &["zh-CN", "en-US", "zh-TW", "en-GB", "de-DE", "ja-JP"],
        &[
            ("sampleRateHz", "16000"),
            ("languageMixing", "first-only"),
            ("supportsStreaming", "true"),
            ("locale.zh-CN", "zh_CN"),
            ("locale.en-US", "en_US"),
            ("locale.zh-TW", "zh_TW"),
            ("locale.en-GB", "en_GB"),
            ("locale.de-DE", "de_DE"),
            ("locale.ja-JP", "ja_JP"),
        ],
    );
    let engine = build_engine(program, model, 50);

    let mut unmapped = AsrOptions::new(Languages::parse("sw").unwrap());
    unmapped.streaming = true;
    assert_eq!(
        engine.start(unmapped).err().expect("unmapped").kind,
        ErrorKind::Unsupported
    );

    let mut mixed_with_unmapped = AsrOptions::new(Languages::parse("en-US+sw").unwrap());
    mixed_with_unmapped.streaming = true;
    assert_eq!(
        engine
            .start(mixed_with_unmapped)
            .err()
            .expect("mixed with unmapped")
            .kind,
        ErrorKind::Unsupported
    );

    let installed_tags: Vec<String> = status
        .locales
        .iter()
        .filter(|entry| entry.state == SystemSpeechAssetState::Installed)
        .map(|entry| entry.locale.replace('_', "-"))
        .collect();
    if installed_tags.len() >= 2 {
        let combo = format!("{}+{}", installed_tags[0], installed_tags[1]);
        let mut multi = AsrOptions::new(Languages::parse(&combo).unwrap());
        multi.streaming = true;

        let mut empty_session = engine
            .start(multi.clone())
            .unwrap_or_else(|err| panic!("multi-language stream start failed for {combo}: {err}"));
        let empty = empty_session.finish().expect("multi-language empty finish");
        assert!(empty.raw_text.is_empty());

        let mut cancelled = engine.start(multi).expect("second multi-language session");
        cancelled.cancel().expect("cancel multi-language session");
    }
}
