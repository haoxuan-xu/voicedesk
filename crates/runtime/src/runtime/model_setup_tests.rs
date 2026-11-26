use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::channel;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use asr_cloud::CloudAsrConfig;
use asr_local::{BackendSpec, RecognitionTuning};
use audio::AudioConfig;
use dictation_api::{
    AudioCaptureSession, AudioSource, HotkeySource, ModelStore, ShortcutListener, TextInjector,
};
use dictation_types::{
    AppError, AppResult, AudioCaptureConfig, AudioDevice, CancelToken, DownloadProgress, ErrorKind,
    HotkeyBinding, HotkeyNotice, HotkeyTriggerMode, InsertMethod, InsertOutcome, KeyCode, Language,
    Languages, ModelDescriptor, ModelId, ModelInstallState, ModelKind, ModelStatus, PlatformTarget,
    ProviderId, ShortcutEvent, ShortcutId, ShortcutState, UserSettings,
};
use engine_worker::WorkerCommand;
use llm_cloud::CloudLlmConfig;
use llm_local::LlmLocalConfig;
use model_store::{LocalModelStore, ModelCatalog, ModelsConfig};
use pipeline::PipelineConfig;

use crate::{DictationRuntime, DictationSetup, RuntimeConfig, RuntimeDeps, RuntimeEvent};

struct StubSpec(&'static str);

impl BackendSpec for StubSpec {
    fn engine_id(&self) -> ProviderId {
        ProviderId::new(self.0)
    }

    fn check(&self, _model: &ModelDescriptor) -> AppResult<()> {
        Ok(())
    }
}

struct NoAudio;

impl AudioSource for NoAudio {
    fn list_devices(&self) -> AppResult<Vec<AudioDevice>> {
        Ok(Vec::new())
    }

    fn start_capture(
        &self,
        _config: AudioCaptureConfig,
    ) -> AppResult<Box<dyn AudioCaptureSession>> {
        Err(AppError::unsupported("audio capture not used in this test"))
    }
}

struct NoInjector;

impl TextInjector for NoInjector {
    fn insert(&self, _text: &str, _method: InsertMethod) -> AppResult<InsertOutcome> {
        Err(AppError::unsupported(
            "text injection not used in this test",
        ))
    }
}

struct NoHotkeys;

impl HotkeySource for NoHotkeys {
    fn register(&self, _binding: HotkeyBinding) -> AppResult<()> {
        Ok(())
    }

    fn unregister(&self, _id: &ShortcutId) -> AppResult<bool> {
        Ok(false)
    }

    fn clear(&self) -> AppResult<()> {
        Ok(())
    }

    fn list_bindings(&self) -> AppResult<Vec<HotkeyBinding>> {
        Ok(Vec::new())
    }

    fn listen(&self, _listener: ShortcutListener) -> AppResult<()> {
        Ok(())
    }

    fn stop_listening(&self) -> AppResult<()> {
        Ok(())
    }
}

fn system_model(id: &str, engine: &str) -> ModelDescriptor {
    let model = ModelDescriptor {
        id: ModelId::new(id),
        name: id.to_owned(),
        kind: ModelKind::Asr,
        engine: ProviderId::new(engine),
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
        supported_languages: vec![Language::parse("is").unwrap()],
    };
    model.validate().unwrap();
    model
}

fn setup_for(model_id: &str) -> DictationSetup {
    let mut settings = UserSettings::new(Languages::parse("is").unwrap());
    settings.asr_model_id = Some(ModelId::new(model_id));
    DictationSetup {
        settings,
        fillers: None,
        terms: Vec::new(),
        correction_prompt: None,
        correction_dictionary_template: None,
        modes: Vec::new(),
        cloud_asrs: Vec::new(),
        custom_llms: Vec::new(),
        learning_enabled: false,
    }
}

#[test]
fn each_engine_uses_its_own_worker_command_and_unmapped_engines_are_unsupported() {
    let catalog = ModelCatalog::new(vec![
        system_model("model-a", "engine-a"),
        system_model("model-b", "engine-b"),
        system_model("model-c", "engine-c"),
    ])
    .unwrap();
    let root = env::temp_dir().join(format!("runtime-worker-routing-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let models = Arc::new(
        LocalModelStore::new(
            catalog.clone(),
            root.clone(),
            &ModelsConfig::bundled().unwrap().download,
            Vec::new(),
        )
        .unwrap(),
    );
    let workers = BTreeMap::from([
        (
            ProviderId::new("engine-a"),
            WorkerCommand::new("no-such-folder/alpha-worker"),
        ),
        (
            ProviderId::new("engine-b"),
            WorkerCommand::new("no-such-folder/beta-worker"),
        ),
    ]);
    let mut recognition = RecognitionTuning::bundled().unwrap();
    recognition
        .execution_providers
        .insert("engine-a".to_owned(), "test-processor".to_owned());
    recognition
        .execution_providers
        .insert("engine-b".to_owned(), "test-processor".to_owned());
    let deps = RuntimeDeps {
        audio: Arc::new(NoAudio),
        system_audio: None,
        injector: Arc::new(NoInjector),
        hotkeys: Arc::new(NoHotkeys),
        models: models as Arc<dyn ModelStore>,
        secrets: None,
        catalog,
        workers,
        llm_helpers: BTreeMap::new(),
        llm_config: LlmLocalConfig::bundled().unwrap(),
        cloud_llm_config: CloudLlmConfig::bundled().unwrap(),
        cloud_config: CloudAsrConfig::bundled().unwrap(),
        pipeline_config: PipelineConfig::bundled().unwrap(),
        audio_config: AudioConfig::bundled().unwrap(),
        recognition,
        config: RuntimeConfig::bundled().unwrap(),
        history: None,
        recordings_dir: None,
        learning: None,
        audio_muter: None,
        sound_cues: None,
    };
    let specs: Vec<Arc<dyn BackendSpec>> = vec![
        Arc::new(StubSpec("engine-a")),
        Arc::new(StubSpec("engine-b")),
        Arc::new(StubSpec("engine-c")),
    ];

    let (tx, rx) = channel();
    let runtime = DictationRuntime::start_with_specs(
        deps,
        specs,
        Arc::new(move |event| {
            let _ = tx.send(event.clone());
        }),
    );
    const EVENT_WAIT: Duration = Duration::from_secs(4);

    runtime.configure(setup_for("model-a"));
    let err_a = match rx.recv_timeout(EVENT_WAIT).expect("engine-a preload event") {
        RuntimeEvent::Failed(err) => err,
        other => panic!("expected Failed for model-a, got {other:?}"),
    };
    assert_eq!(err_a.kind, ErrorKind::AsrEngine, "{err_a}");
    assert!(err_a.message.contains("alpha-worker"), "{err_a}");
    assert!(!err_a.message.contains("beta-worker"), "{err_a}");

    runtime.configure(setup_for("model-b"));
    let err_b = match rx.recv_timeout(EVENT_WAIT).expect("engine-b preload event") {
        RuntimeEvent::Failed(err) => err,
        other => panic!("expected Failed for model-b, got {other:?}"),
    };
    assert_eq!(err_b.kind, ErrorKind::AsrEngine, "{err_b}");
    assert!(err_b.message.contains("beta-worker"), "{err_b}");
    assert!(!err_b.message.contains("alpha-worker"), "{err_b}");

    runtime.configure(setup_for("model-c"));
    let err_c = match rx.recv_timeout(EVENT_WAIT).expect("engine-c setup event") {
        RuntimeEvent::Failed(err) => err,
        other => panic!("expected Failed for model-c, got {other:?}"),
    };
    assert_eq!(err_c.kind, ErrorKind::Unsupported, "{err_c}");
    assert!(err_c.message.contains("model-c"), "{err_c}");

    let mut with_broken_backup = setup_for("model-a");
    with_broken_backup.settings.asr_fallback_model_ids = vec![ModelId::new("model-c")];
    runtime.configure(with_broken_backup);
    let err_primary = match rx
        .recv_timeout(EVENT_WAIT)
        .expect("engine-a preload event with skipped backup")
    {
        RuntimeEvent::Failed(err) => err,
        other => panic!("expected preload Failed for model-a, got {other:?}"),
    };
    assert_eq!(err_primary.kind, ErrorKind::AsrEngine, "{err_primary}");
    assert!(
        err_primary.message.contains("alpha-worker"),
        "{err_primary}"
    );

    let _ = fs::remove_dir_all(&root);
}

#[derive(Default)]
struct DrivenHotkeys {
    listener: Mutex<Option<ShortcutListener>>,
    ready: Condvar,
}

impl DrivenHotkeys {
    fn press(&self, state: ShortcutState, timestamp_ms: u64) {
        let mut guard = self.listener.lock().unwrap();
        while guard.is_none() {
            guard = self.ready.wait(guard).unwrap();
        }
        if let Some(listener) = guard.as_mut() {
            listener(HotkeyNotice::Shortcut(ShortcutEvent {
                binding_id: ShortcutId::new("dictate"),
                state,
                timestamp_ms,
            }));
        }
    }
}

impl HotkeySource for DrivenHotkeys {
    fn register(&self, _binding: HotkeyBinding) -> AppResult<()> {
        Ok(())
    }

    fn unregister(&self, _id: &ShortcutId) -> AppResult<bool> {
        Ok(false)
    }

    fn clear(&self) -> AppResult<()> {
        Ok(())
    }

    fn list_bindings(&self) -> AppResult<Vec<HotkeyBinding>> {
        Ok(Vec::new())
    }

    fn listen(&self, listener: ShortcutListener) -> AppResult<()> {
        *self.listener.lock().unwrap() = Some(listener);
        self.ready.notify_all();
        Ok(())
    }

    fn stop_listening(&self) -> AppResult<()> {
        *self.listener.lock().unwrap() = None;
        Ok(())
    }
}

struct CorruptedModelStore {
    descriptor: ModelDescriptor,
}

impl ModelStore for CorruptedModelStore {
    fn list_catalog(&self) -> AppResult<Vec<ModelDescriptor>> {
        Ok(vec![self.descriptor.clone()])
    }

    fn get_status(&self, id: &ModelId) -> AppResult<Option<ModelStatus>> {
        Ok((id == &self.descriptor.id).then(|| ModelStatus {
            descriptor: self.descriptor.clone(),
            state: ModelInstallState::Corrupted {
                reason: "checksum mismatch".to_owned(),
            },
        }))
    }

    fn list_statuses(&self) -> AppResult<Vec<ModelStatus>> {
        Ok(vec![self.get_status(&self.descriptor.id)?.unwrap()])
    }

    fn install(
        &self,
        _id: &ModelId,
        _progress: &dyn Fn(&DownloadProgress),
        _cancel: &CancelToken,
    ) -> AppResult<ModelStatus> {
        Err(AppError::unsupported("not used in test"))
    }

    fn import_local(&self, _id: &ModelId, _path: &Path) -> AppResult<ModelStatus> {
        Err(AppError::unsupported("not used in test"))
    }

    fn local_path(&self, _id: &ModelId) -> AppResult<Option<PathBuf>> {
        Ok(None)
    }

    fn delete(&self, _id: &ModelId) -> AppResult<bool> {
        Ok(false)
    }

    fn discard_partial(&self, _id: &ModelId) -> AppResult<bool> {
        Ok(false)
    }

    fn mark_loaded(&self, _id: &ModelId, _loaded: bool) -> AppResult<()> {
        Ok(())
    }
}

#[test]
fn corrupted_model_and_setup_failure_emit_start_failed_on_shortcut() {
    let corrupted_model = system_model("model-corrupted", "engine-a");
    let unmapped_model = system_model("model-unmapped", "engine-missing");
    let catalog = ModelCatalog::new(vec![corrupted_model.clone(), unmapped_model]).unwrap();
    let hotkeys = Arc::new(DrivenHotkeys::default());
    let workers = BTreeMap::from([(
        ProviderId::new("engine-a"),
        WorkerCommand::new("no-such-folder/alpha-worker"),
    )]);
    let mut recognition = RecognitionTuning::bundled().unwrap();
    recognition
        .execution_providers
        .insert("engine-a".to_owned(), "test-processor".to_owned());
    let deps = RuntimeDeps {
        audio: Arc::new(NoAudio),
        system_audio: None,
        injector: Arc::new(NoInjector),
        hotkeys: Arc::clone(&hotkeys) as Arc<dyn HotkeySource>,
        models: Arc::new(CorruptedModelStore {
            descriptor: corrupted_model,
        }),
        secrets: None,
        catalog,
        workers,
        llm_helpers: BTreeMap::new(),
        llm_config: LlmLocalConfig::bundled().unwrap(),
        cloud_llm_config: CloudLlmConfig::bundled().unwrap(),
        cloud_config: CloudAsrConfig::bundled().unwrap(),
        pipeline_config: PipelineConfig::bundled().unwrap(),
        audio_config: AudioConfig::bundled().unwrap(),
        recognition,
        config: RuntimeConfig::bundled().unwrap(),
        history: None,
        recordings_dir: None,
        learning: None,
        audio_muter: None,
        sound_cues: None,
    };
    let (tx, rx) = channel();
    let runtime = DictationRuntime::start_with_specs(
        deps,
        vec![Arc::new(StubSpec("engine-a")) as Arc<dyn BackendSpec>],
        Arc::new(move |event| {
            let _ = tx.send(event.clone());
        }),
    );
    const EVENT_WAIT: Duration = Duration::from_secs(4);
    let setup_with_hotkey = |model_id: &str| {
        let mut setup = setup_for(model_id);
        setup.settings.hotkeys = vec![HotkeyBinding {
            id: ShortcutId::new("dictate"),
            modifiers: Vec::new(),
            key: Some(KeyCode::Function(1)),
            trigger_mode: HotkeyTriggerMode::ToggleOnPress,
            mode_id: None,
        }];
        setup
    };

    runtime.configure(setup_with_hotkey("model-corrupted"));
    hotkeys.press(ShortcutState::Pressed, 1);
    hotkeys.press(ShortcutState::Released, 2);
    let err = loop {
        match rx.recv_timeout(EVENT_WAIT).expect("corrupted start event") {
            RuntimeEvent::ModelUnavailable(err) => break err,
            RuntimeEvent::ModelMissing => panic!("corrupted model must not report ModelMissing"),
            RuntimeEvent::StartFailed(err) => {
                panic!("corrupted model must emit ModelUnavailable, not StartFailed: {err}")
            }
            _ => {}
        }
    };
    assert_eq!(err.kind, ErrorKind::ModelStore, "{err}");

    runtime.configure(setup_with_hotkey("model-unmapped"));
    let bg_err = loop {
        match rx.recv_timeout(EVENT_WAIT).expect("setup failed event") {
            RuntimeEvent::Failed(err) => break err,
            RuntimeEvent::StartFailed(err) | RuntimeEvent::ModelUnavailable(err) => {
                panic!("configure must emit Failed, not shortcut error: {err}")
            }
            _ => {}
        }
    };
    assert_eq!(bg_err.kind, ErrorKind::Unsupported, "{bg_err}");

    hotkeys.press(ShortcutState::Pressed, 10);
    hotkeys.press(ShortcutState::Released, 11);
    let start_err = loop {
        match rx.recv_timeout(EVENT_WAIT).expect("shortcut start error") {
            RuntimeEvent::ModelUnavailable(err) => break err,
            RuntimeEvent::ModelMissing => panic!("setup error must not be masked as ModelMissing"),
            RuntimeEvent::StartFailed(err) => {
                panic!("primary setup failure must emit ModelUnavailable, not StartFailed: {err}")
            }
            _ => {}
        }
    };
    assert_eq!(start_err.kind, ErrorKind::Unsupported, "{start_err}");
}
