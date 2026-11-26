use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::sync::mpsc::channel;
use std::time::Duration;

use asr_cloud::CloudAsrConfig;
use asr_local::{ModelBackend, RecognitionTuning};
use audio::AudioConfig;
use dictation_api::{
    AsrEngine, AsrSession, HistoryStore, HotkeySource, ModelStore, SecretStore, TextInjector,
};
use dictation_types::{
    AppError, AppResult, AsrCaps, AsrOptions, InsertMethod, InsertOutcome, Language,
    ModelDescriptor, ModelId, ModelKind, PlatformTarget, ProviderId, SecretString, ShortcutState,
    Transcript,
};
use llm_cloud::CloudLlmConfig;
use llm_local::LlmLocalConfig;
use model_store::{LocalModelStore, ModelCatalog, ModelsConfig};
use pipeline::{PipelineConfig, PipelineEvent};

use super::history_tests::{MemoryHistory, local_model, setup};
use super::llm_tests::fakes::{
    ASR_ENGINE_ID, DrivenHotkeys, FixedAudio, PassThroughSplitter, StubBackend, TempDir,
};
use super::trace::DictationTrace;
use super::{DictationRuntime, RuntimeEvent, TestOverrides};
use crate::{RuntimeConfig, RuntimeDeps};

struct ClipboardFallbackInjector;

impl TextInjector for ClipboardFallbackInjector {
    fn insert(&self, _text: &str, _method: InsertMethod) -> AppResult<InsertOutcome> {
        Err(AppError::injection("paste blocked by focus"))
    }

    fn copy_fallback(
        &self,
        _text: &str,
        diagnostic: &str,
        warning: Option<dictation_types::InjectionWarning>,
    ) -> AppResult<InsertOutcome> {
        Ok(InsertOutcome::fallback_copied(diagnostic, warning))
    }
}

struct StaticSecretStore;

impl SecretStore for StaticSecretStore {
    fn get_secret(&self, _key: &str) -> AppResult<Option<SecretString>> {
        Ok(Some(SecretString::new("test-cloud-key")))
    }

    fn set_secret(&self, _key: &str, _secret: SecretString) -> AppResult<()> {
        Ok(())
    }

    fn delete_secret(&self, _key: &str) -> AppResult<bool> {
        Ok(false)
    }
}

struct TimingOutCloudEngine {
    id: ProviderId,
}

struct TimingOutCloudSession;

impl AsrSession for TimingOutCloudSession {
    fn push_audio(&mut self, _samples: &[f32]) -> AppResult<Option<Transcript>> {
        Err(AppError::timeout("cloud upstream timed out"))
    }

    fn finish(&mut self) -> AppResult<Transcript> {
        Err(AppError::timeout("cloud upstream timed out"))
    }

    fn cancel(&mut self) -> AppResult<()> {
        Ok(())
    }
}

impl AsrEngine for TimingOutCloudEngine {
    fn id(&self) -> ProviderId {
        self.id.clone()
    }

    fn capabilities(&self) -> AsrCaps {
        let mut caps = AsrCaps::new(vec![Language::parse("en").unwrap()], 16_000, false);
        caps.supports_streaming = true;
        caps
    }

    fn interrupt(&self) {}

    fn start(&self, _opts: AsrOptions) -> AppResult<Box<dyn AsrSession>> {
        Ok(Box::new(TimingOutCloudSession))
    }
}

fn cloud_model() -> ModelDescriptor {
    let model = ModelDescriptor {
        id: ModelId::new("cloud-primary-model"),
        name: "Cloud Primary".to_owned(),
        kind: ModelKind::Asr,
        engine: ProviderId::new("cloud-asr-test"),
        group: None,
        license: None,
        capabilities: Vec::new(),
        recommended_for: Vec::new(),
        files: Vec::new(),
        provided_by_system: false,
        runs_in_cloud: true,
        named_paths: Vec::new(),
        engine_settings: vec![
            ("protocol".to_owned(), "token-stream-ws".to_owned()),
            ("endpoint".to_owned(), "wss://example.invalid/ws".to_owned()),
            ("remoteModel".to_owned(), "nova-test".to_owned()),
            ("secretKey".to_owned(), "cloud.test.key".to_owned()),
            ("audioFormat".to_owned(), "pcm_s16le".to_owned()),
            ("sampleRateHz".to_owned(), "16000".to_owned()),
            ("languageMixing".to_owned(), "one".to_owned()),
        ],
        supported_platforms: PlatformTarget::ALL.to_vec(),
        supported_languages: vec![Language::parse("en").unwrap()],
    };
    model.validate().unwrap();
    model
}

#[test]
fn history_records_runtime_fallback_and_delivery_trace_fields() {
    let dir = TempDir::new("fallback-history-trace");
    let catalog = ModelCatalog::new(vec![cloud_model(), local_model()]).unwrap();
    let models = Arc::new(
        LocalModelStore::new(
            catalog.clone(),
            dir.0.clone(),
            &ModelsConfig::bundled().unwrap().download,
            Vec::new(),
        )
        .unwrap(),
    );
    let hotkeys = DrivenHotkeys::new();
    let history = Arc::new(MemoryHistory::default());
    let backend: Arc<dyn ModelBackend> = Arc::new(StubBackend {
        text: "Recognised by backup".to_owned(),
        loads: Arc::new(AtomicUsize::new(0)),
    });
    let (tx, rx) = channel();
    let runtime = DictationRuntime::start_with_overrides(
        RuntimeDeps {
            audio: Arc::new(FixedAudio),
            system_audio: None,
            injector: Arc::new(ClipboardFallbackInjector),
            hotkeys: Arc::clone(&hotkeys) as Arc<dyn HotkeySource>,
            models: models as Arc<dyn ModelStore>,
            secrets: Some(Arc::new(StaticSecretStore)),
            catalog,
            workers: BTreeMap::new(),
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
        TestOverrides {
            backends: Some(vec![backend]),
            splitter: Some(Arc::new(PassThroughSplitter)),
            cloud_engine_factory: Some(Arc::new(|descriptor, _, _, _| {
                Ok(Arc::new(TimingOutCloudEngine {
                    id: ProviderId::new(format!("{}/{}", descriptor.engine, descriptor.id)),
                }))
            })),
            ..TestOverrides::default()
        },
        Arc::new(move |event| {
            let _ = tx.send(event.clone());
        }),
    );

    let mut fallback_setup = setup();
    fallback_setup.settings.asr_model_id = Some(ModelId::new("cloud-primary-model"));
    fallback_setup.settings.asr_fallback_model_ids = vec![ModelId::new("local-history-model")];
    runtime.configure(fallback_setup);
    runtime.pause_shortcuts().unwrap();
    runtime.resume_shortcuts().unwrap();

    const EVENT_WAIT: Duration = Duration::from_secs(4);
    hotkeys.press(ShortcutState::Pressed, 1);
    hotkeys.press(ShortcutState::Released, 2);
    loop {
        match rx.recv_timeout(EVENT_WAIT).unwrap() {
            RuntimeEvent::Listening(_) => break,
            RuntimeEvent::Failed(err) | RuntimeEvent::StartFailed(err) => {
                panic!("unexpected runtime failure before listening: {err}");
            }
            _ => {}
        }
    }
    hotkeys.press(ShortcutState::Pressed, 2);
    hotkeys.press(ShortcutState::Released, 2);
    loop {
        if matches!(
            rx.recv_timeout(EVENT_WAIT).unwrap(),
            RuntimeEvent::Dictation(PipelineEvent::Completed { .. })
        ) {
            break;
        }
    }

    let entries = history.entries();
    assert_eq!(entries.len(), 1);
    let saved = &entries[0];
    assert_eq!(saved.transcript.effective_text(), "Recognised by backup");
    assert!(saved.inserted);
    assert_eq!(saved.engine.as_deref(), Some(ASR_ENGINE_ID));
    assert_eq!(saved.model.as_deref(), Some("local-history-model"));
    assert_eq!(saved.used_fallback, Some(true));
    assert_eq!(saved.primary_failure_kind.as_deref(), Some("timeout"));
    assert_eq!(saved.insert_method.as_deref(), Some("clipboard-fallback"));
    assert!(saved.transcript.timings.get("asr").is_some());
    assert!(saved.transcript.timings.get("clean").is_some());
    assert!(saved.transcript.timings.get("insert").is_some());
    assert!(saved.transcript.timings.total_ms.is_some());
}

fn german_only_backup_model() -> ModelDescriptor {
    let model = ModelDescriptor {
        id: ModelId::new("local-de-only-model"),
        name: "Local German Only".to_owned(),
        kind: ModelKind::Asr,
        engine: ProviderId::new(ASR_ENGINE_ID),
        group: None,
        license: None,
        capabilities: Vec::new(),
        recommended_for: Vec::new(),
        files: Vec::new(),
        provided_by_system: true,
        runs_in_cloud: false,
        named_paths: Vec::new(),
        engine_settings: vec![
            ("sampleRateHz".to_owned(), "16000".to_owned()),
            ("languageMixing".to_owned(), "one".to_owned()),
        ],
        supported_platforms: PlatformTarget::ALL.to_vec(),
        supported_languages: vec![Language::parse("de").unwrap()],
    };
    model.validate().unwrap();
    model
}

#[test]
fn history_and_summary_log_record_skipped_fallback_engines_and_reasons() {
    let dir = TempDir::new("skipped-fallback-trace");
    let catalog = ModelCatalog::new(vec![
        cloud_model(),
        german_only_backup_model(),
        local_model(),
    ])
    .unwrap();
    let models = Arc::new(
        LocalModelStore::new(
            catalog.clone(),
            dir.0.clone(),
            &ModelsConfig::bundled().unwrap().download,
            Vec::new(),
        )
        .unwrap(),
    );
    let hotkeys = DrivenHotkeys::new();
    let history = Arc::new(MemoryHistory::default());
    let backend: Arc<dyn ModelBackend> = Arc::new(StubBackend {
        text: "Recognised after skip".to_owned(),
        loads: Arc::new(AtomicUsize::new(0)),
    });
    let (tx, rx) = channel();
    let runtime = DictationRuntime::start_with_overrides(
        RuntimeDeps {
            audio: Arc::new(FixedAudio),
            system_audio: None,
            injector: Arc::new(ClipboardFallbackInjector),
            hotkeys: Arc::clone(&hotkeys) as Arc<dyn HotkeySource>,
            models: models as Arc<dyn ModelStore>,
            secrets: Some(Arc::new(StaticSecretStore)),
            catalog,
            workers: BTreeMap::new(),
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
        TestOverrides {
            backends: Some(vec![backend]),
            splitter: Some(Arc::new(PassThroughSplitter)),
            cloud_engine_factory: Some(Arc::new(|descriptor, _, _, _| {
                Ok(Arc::new(TimingOutCloudEngine {
                    id: ProviderId::new(format!("{}/{}", descriptor.engine, descriptor.id)),
                }))
            })),
            ..TestOverrides::default()
        },
        Arc::new(move |event| {
            let _ = tx.send(event.clone());
        }),
    );

    let mut fallback_setup = setup();
    fallback_setup.settings.asr_model_id = Some(ModelId::new("cloud-primary-model"));
    fallback_setup.settings.asr_fallback_model_ids = vec![
        ModelId::new("local-de-only-model"),
        ModelId::new("local-history-model"),
    ];
    runtime.configure(fallback_setup);
    runtime.pause_shortcuts().unwrap();
    runtime.resume_shortcuts().unwrap();

    const EVENT_WAIT: Duration = Duration::from_secs(4);
    hotkeys.press(ShortcutState::Pressed, 1);
    hotkeys.press(ShortcutState::Released, 2);
    loop {
        match rx.recv_timeout(EVENT_WAIT).unwrap() {
            RuntimeEvent::Listening(_) => break,
            RuntimeEvent::Failed(err) | RuntimeEvent::StartFailed(err) => {
                panic!("unexpected runtime failure before listening: {err}");
            }
            _ => {}
        }
    }
    hotkeys.press(ShortcutState::Pressed, 2);
    hotkeys.press(ShortcutState::Released, 2);
    let outcome = loop {
        if let RuntimeEvent::Dictation(PipelineEvent::Completed { outcome }) =
            rx.recv_timeout(EVENT_WAIT).unwrap()
        {
            break outcome;
        }
    };

    let entries = history.entries();
    assert_eq!(entries.len(), 1);
    let saved = &entries[0];
    assert_eq!(saved.engine.as_deref(), Some(ASR_ENGINE_ID));
    assert_eq!(saved.model.as_deref(), Some("local-history-model"));
    assert_eq!(saved.used_fallback, Some(true));
    assert_eq!(saved.primary_failure_kind.as_deref(), Some("timeout"));
    assert_eq!(saved.skipped_fallbacks.len(), 1);
    assert_eq!(
        saved.skipped_fallbacks[0].engine,
        format!("{ASR_ENGINE_ID}/local-de-only-model")
    );
    assert!(
        saved.skipped_fallbacks[0]
            .reason
            .contains("unsupported language"),
        "expected language skip reason, got {:?}",
        saved.skipped_fallbacks[0]
    );

    let summary = DictationTrace::from_completed(&outcome).summary_line(
        1_795_552_000_000,
        None,
        &outcome.transcript.timings,
    );
    assert!(
        summary.contains(&format!("skipped={ASR_ENGINE_ID}/local-de-only-model(")),
        "summary line missing skipped engine: {summary}"
    );
    assert!(
        summary.contains("unsupported language"),
        "summary line missing skipped reason: {summary}"
    );
}
