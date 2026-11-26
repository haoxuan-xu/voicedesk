//! End-to-end verification of structured dictation summary logs, error logs, subprocess stderr
//! forwarding, history persistence, deduplication, and strict privacy invariants.

#[path = "dictation_logging/support.rs"]
mod support;

use std::collections::BTreeMap;
use std::env;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::mpsc::channel;
use std::time::Duration;

use asr_cloud::CloudAsrConfig;
use asr_local::{BackendSpec, RecognitionTuning, SherpaOnnxSpec};
use audio::AudioConfig;
use dictation_api::{HistoryStore, HotkeySource, ModelStore};
use dictation_types::{
    HotkeyBinding, HotkeyTriggerMode, InsertMethod, KeyCode, Languages, ModelId, OutputTiming,
    RecordingSource, ShortcutId, ShortcutState, Term, TermId, TermKind, TermSource, UserSettings,
};
use engine_worker::WorkerCommand;
use llm_cloud::CloudLlmConfig;
use llm_local::LlmLocalConfig;
use model_store::{LocalModelStore, ModelCatalog, ModelsConfig};
use pipeline::{PipelineConfig, PipelineEvent};
use runtime::{DictationRuntime, DictationSetup, RuntimeConfig, RuntimeDeps, RuntimeEvent};
use storage::HistoryFile;
use support::{
    CHILD_ENV, DrivenHotkeys, FallbackCopyInjector, RecordingLogger, SECRET_API_KEY,
    SECRET_DICT_ALIAS, SECRET_DICT_TERM, SECRET_TRANSCRIPT, StubSecretStore, TempDir, ToneAudio,
    WORKER_STDERR_LINE, local_model, run_fake_worker,
};

fn main() -> ExitCode {
    if env::var_os(CHILD_ENV).is_some() {
        return run_fake_worker();
    }

    log::set_logger(RecordingLogger::global()).expect("install test logger");
    log::set_max_level(log::LevelFilter::Trace);

    // SAFETY: single-threaded harness setup before spawning worker subprocess.
    unsafe {
        env::set_var(CHILD_ENV, "1");
    }

    let dir = TempDir::new("e2e");
    let catalog = ModelCatalog::new(vec![local_model()]).unwrap();
    let models = Arc::new(
        LocalModelStore::new(
            catalog.clone(),
            dir.0.join("models"),
            &ModelsConfig::bundled().unwrap().download,
            Vec::new(),
        )
        .unwrap(),
    );
    let history = Arc::new(HistoryFile::open(&dir.0.join("history.db")).unwrap());
    let hotkeys = Arc::new(DrivenHotkeys::new());
    let mut workers = BTreeMap::new();
    workers.insert(
        SherpaOnnxSpec::new().engine_id(),
        WorkerCommand::new(env::current_exe().expect("current test executable")),
    );

    let (tx, rx) = channel();
    let runtime = DictationRuntime::start(
        RuntimeDeps {
            audio: Arc::new(ToneAudio),
            system_audio: None,
            injector: Arc::new(FallbackCopyInjector),
            hotkeys: Arc::clone(&hotkeys) as Arc<dyn HotkeySource>,
            models: models as Arc<dyn ModelStore>,
            secrets: Some(Arc::new(StubSecretStore)),
            catalog,
            workers,
            llm_helpers: BTreeMap::new(),
            llm_config: LlmLocalConfig::bundled().unwrap(),
            cloud_llm_config: CloudLlmConfig::bundled().unwrap(),
            cloud_config: CloudAsrConfig::bundled().unwrap(),
            pipeline_config: PipelineConfig::bundled().unwrap(),
            audio_config: AudioConfig::bundled().unwrap(),
            recognition: RecognitionTuning::bundled().unwrap(),
            config: RuntimeConfig::bundled().unwrap(),
            history: Some(Arc::clone(&history) as Arc<dyn HistoryStore>),
            recordings_dir: None,
            learning: None,
            audio_muter: None,
            sound_cues: None,
        },
        Arc::new(move |event| {
            let _ = tx.send(event.clone());
        }),
    );

    let mut settings = UserSettings::new(Languages::parse("en").unwrap());
    settings.history_enabled = true;
    settings.asr_model_id = Some(ModelId::new("sherpa-log-test"));
    settings.recording_source = Some(RecordingSource::Microphone);
    settings.insert_method = Some(InsertMethod::PasteWithClipboardRestore);
    settings.output_timing = Some(OutputTiming::AtTheEnd);
    settings.hotkeys = vec![
        HotkeyBinding {
            id: ShortcutId::new("dictate"),
            modifiers: Vec::new(),
            key: Some(KeyCode::Function(1)),
            trigger_mode: HotkeyTriggerMode::ToggleOnPress,
            mode_id: None,
        },
        HotkeyBinding {
            id: ShortcutId::new("conflict"),
            modifiers: Vec::new(),
            key: Some(KeyCode::Function(2)),
            trigger_mode: HotkeyTriggerMode::ToggleOnPress,
            mode_id: None,
        },
    ];
    let term = Term::new(
        TermId::new("term-1"),
        SECRET_DICT_TERM,
        TermKind::Word,
        None,
    )
    .unwrap()
    .with_aliases(vec![SECRET_DICT_ALIAS.to_owned()])
    .with_source(TermSource::Manual);

    runtime.configure(DictationSetup {
        settings,
        fillers: None,
        terms: vec![term],
        correction_prompt: None,
        correction_dictionary_template: None,
        modes: Vec::new(),
        cloud_asrs: Vec::new(),
        custom_llms: Vec::new(),
        learning_enabled: false,
    });

    const WAIT: Duration = Duration::from_secs(10);
    loop {
        match rx.recv_timeout(WAIT).expect("wait for model load") {
            RuntimeEvent::ModelLoaded(_) => break,
            RuntimeEvent::Failed(err) if err.kind == dictation_types::ErrorKind::Hotkey => {}
            RuntimeEvent::Failed(err) => {
                panic!("unexpected runtime failure before model load: {err}");
            }
            _ => {}
        }
    }

    hotkeys.press(ShortcutState::Pressed, 10);
    hotkeys.press(ShortcutState::Released, 20);
    loop {
        if matches!(rx.recv_timeout(WAIT).unwrap(), RuntimeEvent::Listening(_)) {
            break;
        }
    }
    std::thread::sleep(Duration::from_millis(80));
    hotkeys.press(ShortcutState::Pressed, 100);
    hotkeys.press(ShortcutState::Released, 110);

    loop {
        match rx.recv_timeout(WAIT).expect("wait for completion") {
            RuntimeEvent::Dictation(PipelineEvent::Completed { .. }) => break,
            RuntimeEvent::Dictation(PipelineEvent::Failed { error, .. }) => {
                panic!("unexpected dictation failure: {error}");
            }
            _ => {}
        }
    }

    let entries = history
        .search(&dictation_types::HistoryQuery::default())
        .unwrap();
    assert_eq!(entries.len(), 1);
    let saved = &entries[0];
    assert_eq!(saved.transcript.effective_text(), SECRET_TRANSCRIPT);
    assert_eq!(saved.engine.as_deref(), Some("sherpa-onnx"));
    assert_eq!(saved.model.as_deref(), Some("sherpa-log-test"));
    assert_eq!(saved.used_fallback, Some(false));
    assert_eq!(saved.primary_failure_kind, None);
    assert_eq!(saved.insert_method.as_deref(), Some("clipboard-fallback"));
    assert!(saved.transcript.timings.get("asr").is_some());
    assert!(saved.transcript.timings.get("clean").is_some());
    assert!(saved.transcript.timings.get("insert").is_some());
    assert!(saved.transcript.timings.total_ms.is_some());

    let logs = RecordingLogger::global().snapshot();

    let summary = logs
        .iter()
        .find(|(level, target, msg)| {
            *level == log::Level::Info
                && target == "voicedeck::dictation"
                && msg.starts_with("dictation completed ")
        })
        .map(|(_, _, msg)| msg.clone())
        .expect("missing Info dictation summary log");
    for required in [
        "at_ms=",
        "mode=dictation",
        "engine=sherpa-onnx",
        "model=sherpa-log-test",
        "fallback=false",
        "primary_failure=none",
        "skipped=none",
        "insert=clipboard-fallback",
        "timings=",
        "asr=",
        "clean=",
        "insert=",
        "total=",
        "ms",
    ] {
        assert!(
            summary.contains(required),
            "summary line missing '{required}': {summary}"
        );
    }

    let shortcut_errors: Vec<_> = logs
        .iter()
        .filter(|(level, target, msg)| {
            *level == log::Level::Error
                && target == "runtime::shortcuts"
                && msg.contains("conflict")
        })
        .collect();
    assert_eq!(
        shortcut_errors.len(),
        1,
        "expected exactly one Error log for shortcut conflict, got: {shortcut_errors:?}"
    );

    assert!(
        logs.iter().any(|(_, target, msg)| {
            target == "subprocess::worker" && msg.contains(WORKER_STDERR_LINE)
        }),
        "missing forwarded worker stderr log; logs={logs:?}"
    );

    for (level, target, msg) in &logs {
        for forbidden in [
            SECRET_TRANSCRIPT,
            SECRET_DICT_TERM,
            SECRET_DICT_ALIAS,
            SECRET_API_KEY,
        ] {
            assert!(
                !msg.contains(forbidden),
                "log [{level}][{target}] leaked sensitive content '{forbidden}': {msg}"
            );
        }
    }

    println!("test dictation_logging_summary_and_privacy ... ok");
    println!("sample summary: {summary}");
    ExitCode::SUCCESS
}
