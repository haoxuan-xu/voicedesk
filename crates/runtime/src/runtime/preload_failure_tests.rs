use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use asr_cloud::CloudAsrConfig;
use asr_local::{BackendSpec, ModelBackend, RecognitionTuning, SpeechModel};
use audio::AudioConfig;
use dictation_api::{HotkeySource, ModelStore, TextInjector};
use dictation_types::{
    AppError, AppResult, AsrOptions, CancelToken, DownloadProgress, ErrorKind, HotkeyBinding,
    HotkeyTriggerMode, InsertMethod, KeyCode, Language, Languages, ModelDescriptor, ModelFile,
    ModelId, ModelInstallState, ModelKind, ModelStatus, OutputTiming, PlatformTarget, ProviderId,
    RecordingSource, ShortcutId, ShortcutState, UserSettings,
};
use llm_cloud::CloudLlmConfig;
use llm_local::LlmLocalConfig;
use model_store::ModelCatalog;
use pipeline::{PipelineConfig, PipelineEvent};

use super::llm_tests::fakes::{
    ASR_ENGINE_ID, DICTATE_SHORTCUT_ID, DrivenHotkeys, FixedAudio, PassThroughSplitter,
    RecordingInjector,
};
use super::{DictationRuntime, DictationSetup, RuntimeEvent, TestOverrides};
use crate::{RuntimeConfig, RuntimeDeps};

const MODEL_A: &str = "local-model-a";
const MODEL_B: &str = "local-model-b";
const EVENT_WAIT: Duration = Duration::from_secs(4);

struct StaticSpeechModel;

impl SpeechModel for StaticSpeechModel {
    fn recognise(
        &self,
        _samples: &[f32],
        _sample_rate_hz: u32,
        _opts: &AsrOptions,
        _cancel: &CancelToken,
    ) -> AppResult<String> {
        Ok("Dictated words".to_owned())
    }
}

struct ControllableBackend {
    fail_for: Arc<Mutex<BTreeMap<ModelId, AppError>>>,
    loads: Arc<AtomicUsize>,
}

impl BackendSpec for ControllableBackend {
    fn engine_id(&self) -> ProviderId {
        ProviderId::new(ASR_ENGINE_ID)
    }

    fn check(&self, _model: &ModelDescriptor) -> AppResult<()> {
        Ok(())
    }
}

impl ModelBackend for ControllableBackend {
    fn load(
        &self,
        model: &ModelDescriptor,
        _dir: &Path,
        _tuning: &RecognitionTuning,
        _cancel: &CancelToken,
    ) -> AppResult<Box<dyn SpeechModel>> {
        self.loads.fetch_add(1, Ordering::SeqCst);
        if let Some(error) = self.fail_for.lock().unwrap().get(&model.id).cloned() {
            return Err(error);
        }
        Ok(Box::new(StaticSpeechModel))
    }
}

struct InstalledStore(ModelCatalog);

impl InstalledStore {
    fn status(descriptor: ModelDescriptor) -> ModelStatus {
        ModelStatus {
            descriptor,
            state: ModelInstallState::Installed {
                local_path: String::new(),
                loaded_in_memory: false,
            },
        }
    }
}

impl ModelStore for InstalledStore {
    fn list_catalog(&self) -> AppResult<Vec<ModelDescriptor>> {
        Ok(self.0.entries().to_vec())
    }

    fn list_statuses(&self) -> AppResult<Vec<ModelStatus>> {
        Ok(self.0.entries().iter().cloned().map(Self::status).collect())
    }

    fn get_status(&self, id: &ModelId) -> AppResult<Option<ModelStatus>> {
        Ok(self.0.get(id).cloned().map(Self::status))
    }

    fn install(
        &self,
        _id: &ModelId,
        _progress: &dyn Fn(&DownloadProgress),
        _cancel: &CancelToken,
    ) -> AppResult<ModelStatus> {
        Err(AppError::unsupported("unused"))
    }

    fn delete(&self, _id: &ModelId) -> AppResult<bool> {
        Ok(false)
    }

    fn discard_partial(&self, _id: &ModelId) -> AppResult<bool> {
        Ok(false)
    }

    fn import_local(&self, _id: &ModelId, _from: &Path) -> AppResult<ModelStatus> {
        Err(AppError::unsupported("unused"))
    }

    fn local_path(&self, id: &ModelId) -> AppResult<Option<PathBuf>> {
        Ok(self.0.get(id).map(|_| PathBuf::from("installed")))
    }

    fn mark_loaded(&self, _id: &ModelId, _loaded: bool) -> AppResult<()> {
        Ok(())
    }
}

fn local_model(id: &str) -> ModelDescriptor {
    let model = ModelDescriptor {
        id: ModelId::new(id),
        name: id.to_owned(),
        kind: ModelKind::Asr,
        engine: ProviderId::new(ASR_ENGINE_ID),
        group: None,
        license: None,
        capabilities: Vec::new(),
        recommended_for: Vec::new(),
        files: vec![ModelFile {
            path: "weights.bin".to_owned(),
            size_bytes: 1,
            sha256: "00".repeat(32),
            download_urls: vec!["https://example.invalid/weights.bin".to_owned()],
            unpack: None,
        }],
        provided_by_system: false,
        runs_in_cloud: false,
        named_paths: Vec::new(),
        engine_settings: vec![
            ("sampleRateHz".to_owned(), "16000".to_owned()),
            ("languageMixing".to_owned(), "mixed".to_owned()),
        ],
        supported_platforms: PlatformTarget::ALL.to_vec(),
        supported_languages: vec![Language::parse("en").unwrap()],
    };
    model.validate().unwrap();
    model
}

fn setup_for(model_id: &str) -> DictationSetup {
    let mut settings = UserSettings::new(Languages::parse("en").unwrap());
    settings.asr_model_id = Some(ModelId::new(model_id));
    settings.recording_source = Some(RecordingSource::Microphone);
    settings.insert_method = Some(InsertMethod::CopyOnly);
    settings.output_timing = Some(OutputTiming::AtTheEnd);
    settings.hotkeys = vec![HotkeyBinding {
        id: ShortcutId::new(DICTATE_SHORTCUT_ID),
        modifiers: Vec::new(),
        key: Some(KeyCode::Function(1)),
        trigger_mode: HotkeyTriggerMode::ToggleOnPress,
        mode_id: None,
    }];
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

fn wait_for<T>(rx: &Receiver<RuntimeEvent>, mut pick: impl FnMut(RuntimeEvent) -> Option<T>) -> T {
    loop {
        let event = rx
            .recv_timeout(EVENT_WAIT)
            .expect("timed out waiting for runtime event");
        if let Some(found) = pick(event) {
            return found;
        }
    }
}

fn tap(hotkeys: &DrivenHotkeys, ts: &mut u64) {
    hotkeys.press(ShortcutState::Pressed, *ts);
    hotkeys.press(ShortcutState::Released, *ts + 1);
    *ts += 2;
}

fn complete_dictation(
    hotkeys: &DrivenHotkeys,
    rx: &Receiver<RuntimeEvent>,
    injector: &RecordingInjector,
    ts: &mut u64,
) {
    tap(hotkeys, ts);
    wait_for(rx, |event| match event {
        RuntimeEvent::Listening(_) => Some(()),
        RuntimeEvent::ModelUnavailable(err) | RuntimeEvent::StartFailed(err) => {
            panic!("expected Listening, got start error: {err}")
        }
        _ => None,
    });
    tap(hotkeys, ts);
    wait_for(rx, |event| {
        matches!(
            event,
            RuntimeEvent::Dictation(PipelineEvent::Completed { .. })
        )
        .then_some(())
    });
    assert_eq!(injector.take(), ["Dictated words"]);
}

struct PreloadHarness {
    runtime: DictationRuntime,
    fail_for: Arc<Mutex<BTreeMap<ModelId, AppError>>>,
    loads: Arc<AtomicUsize>,
    hotkeys: Arc<DrivenHotkeys>,
    injector: Arc<RecordingInjector>,
    rx: Receiver<RuntimeEvent>,
}

fn start_harness(initial_failures: Vec<(&str, AppError)>) -> PreloadHarness {
    let catalog = ModelCatalog::new(vec![local_model(MODEL_A), local_model(MODEL_B)]).unwrap();
    let fail_for = Arc::new(Mutex::new(
        initial_failures
            .into_iter()
            .map(|(id, err)| (ModelId::new(id), err))
            .collect::<BTreeMap<_, _>>(),
    ));
    let loads = Arc::new(AtomicUsize::new(0));
    let hotkeys = DrivenHotkeys::new();
    let injector = RecordingInjector::new();
    let backend: Arc<dyn ModelBackend> = Arc::new(ControllableBackend {
        fail_for: Arc::clone(&fail_for),
        loads: Arc::clone(&loads),
    });
    let deps = RuntimeDeps {
        audio: Arc::new(FixedAudio),
        system_audio: None,
        injector: Arc::clone(&injector) as Arc<dyn TextInjector>,
        hotkeys: Arc::clone(&hotkeys) as Arc<dyn HotkeySource>,
        models: Arc::new(InstalledStore(catalog.clone())),
        secrets: None,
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
        history: None,
        recordings_dir: None,
        learning: None,
        audio_muter: None,
        sound_cues: None,
    };
    let (tx, rx) = channel();
    let runtime = DictationRuntime::start_with_overrides(
        deps,
        TestOverrides {
            backends: Some(vec![backend]),
            splitter: Some(Arc::new(PassThroughSplitter)),
            ..TestOverrides::default()
        },
        Arc::new(move |event| drop(tx.send(event.clone()))),
    );
    PreloadHarness {
        runtime,
        fail_for,
        loads,
        hotkeys,
        injector,
        rx,
    }
}

#[test]
fn primary_preload_failure_blocks_recording_until_model_switches_or_loads_successfully() {
    let h = start_harness(vec![(
        MODEL_A,
        AppError::asr("worker exited during model init"),
    )]);
    let mut ts = 1;

    h.runtime.configure(setup_for(MODEL_A));
    let preload_err = wait_for(&h.rx, |event| match event {
        RuntimeEvent::Failed(error) => Some(error),
        _ => None,
    });
    assert_eq!(preload_err.kind, ErrorKind::AsrEngine);
    assert_eq!(h.loads.load(Ordering::SeqCst), 1);

    tap(&h.hotkeys, &mut ts);
    let start_err = wait_for(&h.rx, |event| match event {
        RuntimeEvent::ModelUnavailable(error) => Some(error),
        RuntimeEvent::Listening(_) => {
            panic!("preload failure must block recording and must not emit Listening")
        }
        RuntimeEvent::ModelMissing => panic!("preload failure must not report ModelMissing"),
        _ => None,
    });
    assert_eq!(start_err.kind, ErrorKind::AsrEngine);
    assert!(
        start_err
            .message
            .contains("worker exited during model init"),
        "{start_err}"
    );
    let retry_err = wait_for(&h.rx, |event| match event {
        RuntimeEvent::Failed(error) => Some(error),
        _ => None,
    });
    assert_eq!(retry_err.kind, ErrorKind::AsrEngine);
    assert!(h.loads.load(Ordering::SeqCst) >= 2);

    h.runtime.configure(setup_for(MODEL_B));
    wait_for(&h.rx, |event| {
        matches!(event, RuntimeEvent::ModelLoaded(id) if id == ModelId::new(MODEL_B)).then_some(())
    });
    complete_dictation(&h.hotkeys, &h.rx, &h.injector, &mut ts);

    h.fail_for.lock().unwrap().clear();
    h.runtime.configure(setup_for(MODEL_A));
    wait_for(&h.rx, |event| {
        matches!(event, RuntimeEvent::ModelLoaded(id) if id == ModelId::new(MODEL_A)).then_some(())
    });
    complete_dictation(&h.hotkeys, &h.rx, &h.injector, &mut ts);
}

#[test]
fn same_model_recovers_after_shortcut_retry_same_models_configure_and_reinstall_clear() {
    let h = start_harness(vec![(MODEL_A, AppError::asr("transient load failure"))]);
    let mut ts = 1;

    h.runtime.configure(setup_for(MODEL_A));
    wait_for(&h.rx, |event| {
        matches!(event, RuntimeEvent::Failed(_)).then_some(())
    });
    h.fail_for.lock().unwrap().clear();

    tap(&h.hotkeys, &mut ts);
    wait_for(&h.rx, |event| match event {
        RuntimeEvent::ModelUnavailable(err) if err.kind == ErrorKind::AsrEngine => Some(()),
        RuntimeEvent::Listening(_) => panic!("first press must surface saved error"),
        _ => None,
    });
    wait_for(&h.rx, |event| {
        matches!(event, RuntimeEvent::ModelLoaded(id) if id == ModelId::new(MODEL_A)).then_some(())
    });
    complete_dictation(&h.hotkeys, &h.rx, &h.injector, &mut ts);

    let h2 = start_harness(vec![(MODEL_A, AppError::asr("corrupted weights"))]);
    let mut ts2 = 1;
    h2.runtime.configure(setup_for(MODEL_A));
    wait_for(&h2.rx, |event| {
        matches!(event, RuntimeEvent::Failed(_)).then_some(())
    });
    h2.fail_for.lock().unwrap().clear();
    h2.runtime.configure(setup_for(MODEL_A));
    wait_for(&h2.rx, |event| {
        matches!(event, RuntimeEvent::ModelLoaded(id) if id == ModelId::new(MODEL_A)).then_some(())
    });
    complete_dictation(&h2.hotkeys, &h2.rx, &h2.injector, &mut ts2);

    let h3 = start_harness(vec![(MODEL_A, AppError::asr("missing file before import"))]);
    let mut ts3 = 1;
    h3.runtime.configure(setup_for(MODEL_A));
    wait_for(&h3.rx, |event| {
        matches!(event, RuntimeEvent::Failed(_)).then_some(())
    });
    h3.fail_for.lock().unwrap().clear();
    h3.runtime.clear_preload_failure(&ModelId::new(MODEL_A));
    wait_for(&h3.rx, |event| {
        matches!(event, RuntimeEvent::ModelLoaded(id) if id == ModelId::new(MODEL_A)).then_some(())
    });
    complete_dictation(&h3.hotkeys, &h3.rx, &h3.injector, &mut ts3);
}

#[test]
fn preload_failure_preserves_error_kind_and_ignores_cancelled_preload() {
    let h = start_harness(vec![
        (
            MODEL_A,
            AppError::system_speech_asset_missing("asset missing"),
        ),
        (MODEL_B, AppError::cancelled("load cancelled")),
    ]);
    let mut ts = 1;

    h.runtime.configure(setup_for(MODEL_A));
    let preload_err = wait_for(&h.rx, |event| match event {
        RuntimeEvent::Failed(error) => Some(error),
        _ => None,
    });
    assert_eq!(preload_err.kind, ErrorKind::SystemSpeechAssetMissing);

    tap(&h.hotkeys, &mut ts);
    let start_err = wait_for(&h.rx, |event| match event {
        RuntimeEvent::ModelUnavailable(error) => Some(error),
        RuntimeEvent::Listening(_) => panic!("preload failure must block recording"),
        _ => None,
    });
    assert_eq!(start_err.kind, ErrorKind::SystemSpeechAssetMissing);
    wait_for(&h.rx, |event| {
        matches!(event, RuntimeEvent::Failed(_)).then_some(())
    });

    h.runtime.configure(setup_for(MODEL_B));
    let cancel_err = wait_for(&h.rx, |event| match event {
        RuntimeEvent::Failed(error) => Some(error),
        _ => None,
    });
    assert_eq!(cancel_err.kind, ErrorKind::Cancelled);

    h.fail_for.lock().unwrap().remove(&ModelId::new(MODEL_B));
    complete_dictation(&h.hotkeys, &h.rx, &h.injector, &mut ts);
}
