use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use asr_cloud::CloudAsrConfig;
use asr_local::{BackendSpec, ModelBackend, RecognitionTuning, SpeechModel};
use audio::AudioConfig;
use dictation_api::{AudioSource, Clock, HotkeySource, ModelStore, TextInjector};
use dictation_types::{
    AppError, AppResult, AsrOptions, CancelToken, DownloadProgress, HotkeyBinding,
    HotkeyTriggerMode, InsertMethod, KeyCode, Language, Languages, ModelDescriptor, ModelFile,
    ModelId, ModelInstallState, ModelKind, ModelStatus, OutputTiming, PlatformTarget, ProviderId,
    RecordingSource, ShortcutId, ShortcutState, UserSettings,
};
use llm_cloud::CloudLlmConfig;
use llm_local::LlmLocalConfig;
use model_store::ModelCatalog;
use pipeline::PipelineConfig;

use super::super::llm_tests::fakes::{
    ASR_ENGINE_ID, DICTATE_SHORTCUT_ID, DrivenHotkeys, FixedAudio, PassThroughSplitter,
    RecordingInjector,
};
use super::super::{DictationRuntime, DictationSetup, RuntimeEvent, TestOverrides};
use crate::{RuntimeConfig, RuntimeDeps};

pub(super) const PRIMARY_MODEL_ID: &str = "local-immediate-primary";
pub(super) const BACKUP_MODEL_ID: &str = "local-immediate-backup";
pub(super) const ONE_HOUR_MS: u64 = 3_600_000;
pub(super) const EVENT_WAIT: Duration = Duration::from_secs(4);
pub(super) const STATE_WAIT: Duration = Duration::from_secs(2);

struct FrozenClock(AtomicU64);

impl FrozenClock {
    fn new() -> Arc<Self> {
        Arc::new(Self(AtomicU64::new(10_000)))
    }
}

impl Clock for FrozenClock {
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }

    fn monotonic_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

pub(super) struct Gate {
    state: Mutex<(bool, bool)>,
    cv: Condvar,
}

impl Gate {
    pub(super) fn closed() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new((false, false)),
            cv: Condvar::new(),
        })
    }

    pub(super) fn wait_until_open(&self) {
        let mut state = self.state.lock().unwrap();
        state.0 = true;
        self.cv.notify_all();
        while !state.1 {
            state = self.cv.wait(state).unwrap();
        }
    }

    pub(super) fn wait_until_entered(&self) {
        let mut state = self.state.lock().unwrap();
        let deadline = Instant::now() + EVENT_WAIT;
        while !state.0 {
            let remaining = deadline.saturating_duration_since(Instant::now());
            assert!(!remaining.is_zero(), "timed out waiting to enter gate");
            let (guard, _) = self.cv.wait_timeout(state, remaining).unwrap();
            state = guard;
        }
    }

    pub(super) fn is_open(&self) -> bool {
        self.state.lock().unwrap().1
    }

    pub(super) fn release(&self) {
        self.state.lock().unwrap().1 = true;
        self.cv.notify_all();
    }
}

#[derive(Default)]
pub(super) struct ModelCounters {
    pub(super) loads: AtomicUsize,
    pub(super) drops: AtomicUsize,
    pub(super) live: AtomicUsize,
}

struct TrackedSpeechModel {
    id: ModelId,
    counters: Arc<ModelCounters>,
    fail_recognise: Arc<AtomicBool>,
    fail_models: Arc<Mutex<BTreeSet<ModelId>>>,
    recognise_started: Arc<Mutex<Option<Sender<()>>>>,
    recognise_gate: Arc<Mutex<Option<Arc<Gate>>>>,
}

impl Drop for TrackedSpeechModel {
    fn drop(&mut self) {
        self.counters.drops.fetch_add(1, Ordering::SeqCst);
        self.counters.live.fetch_sub(1, Ordering::SeqCst);
    }
}

impl SpeechModel for TrackedSpeechModel {
    fn recognise(
        &self,
        _samples: &[f32],
        _sample_rate_hz: u32,
        _opts: &AsrOptions,
        cancel: &CancelToken,
    ) -> AppResult<String> {
        if let Some(tx) = self.recognise_started.lock().unwrap().take() {
            let _ = tx.send(());
        }
        if let Some(gate) = self.recognise_gate.lock().unwrap().clone() {
            while !cancel.is_cancelled() {
                if gate.is_open() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            if cancel.is_cancelled() {
                return Err(AppError::cancelled("recognition cancelled during test"));
            }
        }
        if self.fail_recognise.load(Ordering::SeqCst) {
            return Err(AppError::asr(format!(
                "simulated ASR failure for {}",
                self.id
            )));
        }
        if self.fail_models.lock().unwrap().contains(&self.id) {
            return Err(
                AppError::asr(format!("simulated retryable ASR failure for {}", self.id))
                    .with_retryable(true),
            );
        }
        Ok(format!("Recognised by {}", self.id))
    }
}

pub(super) struct TrackingBackend {
    pub(super) counters: Arc<ModelCounters>,
    pub(super) fail_recognise: Arc<AtomicBool>,
    pub(super) fail_models: Arc<Mutex<BTreeSet<ModelId>>>,
    pub(super) load_gate: Arc<Mutex<Option<Arc<Gate>>>>,
    pub(super) recognise_started: Arc<Mutex<Option<Sender<()>>>>,
    pub(super) recognise_gate: Arc<Mutex<Option<Arc<Gate>>>>,
}

impl TrackingBackend {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            counters: Arc::new(ModelCounters::default()),
            fail_recognise: Arc::new(AtomicBool::new(false)),
            fail_models: Arc::new(Mutex::new(BTreeSet::new())),
            load_gate: Arc::new(Mutex::new(None)),
            recognise_started: Arc::new(Mutex::new(None)),
            recognise_gate: Arc::new(Mutex::new(None)),
        })
    }
}

impl BackendSpec for TrackingBackend {
    fn engine_id(&self) -> ProviderId {
        ProviderId::new(ASR_ENGINE_ID)
    }

    fn check(&self, _model: &ModelDescriptor) -> AppResult<()> {
        Ok(())
    }
}

impl ModelBackend for TrackingBackend {
    fn load(
        &self,
        model: &ModelDescriptor,
        _dir: &Path,
        _tuning: &RecognitionTuning,
        _cancel: &CancelToken,
    ) -> AppResult<Box<dyn SpeechModel>> {
        if let Some(gate) = self.load_gate.lock().unwrap().clone() {
            gate.wait_until_open();
        }
        self.counters.loads.fetch_add(1, Ordering::SeqCst);
        self.counters.live.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(TrackedSpeechModel {
            id: model.id.clone(),
            counters: Arc::clone(&self.counters),
            fail_recognise: Arc::clone(&self.fail_recognise),
            fail_models: Arc::clone(&self.fail_models),
            recognise_started: Arc::clone(&self.recognise_started),
            recognise_gate: Arc::clone(&self.recognise_gate),
        }))
    }
}

pub(super) struct TrackingModelStore {
    catalog: ModelCatalog,
    loaded: Mutex<BTreeSet<ModelId>>,
}

impl TrackingModelStore {
    fn new(catalog: ModelCatalog) -> Arc<Self> {
        Arc::new(Self {
            catalog,
            loaded: Mutex::new(BTreeSet::new()),
        })
    }

    pub(super) fn is_loaded(&self, id: &str) -> bool {
        self.loaded.lock().unwrap().contains(&ModelId::new(id))
    }

    fn status(&self, descriptor: ModelDescriptor) -> ModelStatus {
        let loaded_in_memory = self.loaded.lock().unwrap().contains(&descriptor.id);
        ModelStatus {
            descriptor,
            state: ModelInstallState::Installed {
                local_path: String::new(),
                loaded_in_memory,
            },
        }
    }
}

impl ModelStore for TrackingModelStore {
    fn list_catalog(&self) -> AppResult<Vec<ModelDescriptor>> {
        Ok(self.catalog.entries().to_vec())
    }

    fn list_statuses(&self) -> AppResult<Vec<ModelStatus>> {
        Ok(self
            .catalog
            .entries()
            .iter()
            .cloned()
            .map(|descriptor| self.status(descriptor))
            .collect())
    }

    fn get_status(&self, id: &ModelId) -> AppResult<Option<ModelStatus>> {
        Ok(self
            .catalog
            .get(id)
            .cloned()
            .map(|descriptor| self.status(descriptor)))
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
        Ok(self
            .catalog
            .get(id)
            .map(|_| PathBuf::from("/tmp/fake-model")))
    }

    fn mark_loaded(&self, id: &ModelId, loaded: bool) -> AppResult<()> {
        let mut guard = self.loaded.lock().unwrap();
        if loaded {
            guard.insert(id.clone());
        } else {
            guard.remove(id);
        }
        Ok(())
    }
}

fn descriptor(id: &str) -> ModelDescriptor {
    ModelDescriptor {
        id: ModelId::new(id),
        name: id.to_owned(),
        kind: ModelKind::Asr,
        engine: ProviderId::new(ASR_ENGINE_ID),
        group: None,
        license: None,
        capabilities: Vec::new(),
        recommended_for: Vec::new(),
        files: vec![ModelFile {
            path: "model.bin".to_owned(),
            download_urls: vec!["https://example.invalid/model.bin".to_owned()],
            sha256: "0".repeat(64),
            size_bytes: 16,
            unpack: None,
        }],
        provided_by_system: false,
        runs_in_cloud: false,
        named_paths: Vec::new(),
        engine_settings: vec![
            ("sampleRateHz".to_owned(), "16000".to_owned()),
            ("languageMixing".to_owned(), "one".to_owned()),
        ],
        supported_platforms: PlatformTarget::ALL.to_vec(),
        supported_languages: vec![Language::parse("en").unwrap()],
    }
}

pub(super) fn setup_with(
    model_idle_unload_secs: Option<u64>,
    fallbacks: &[&str],
) -> DictationSetup {
    let mut settings = UserSettings::new(Languages::parse("en").unwrap());
    settings.asr_model_id = Some(ModelId::new(PRIMARY_MODEL_ID));
    settings.asr_fallback_model_ids = fallbacks.iter().map(|id| ModelId::new(*id)).collect();
    settings.recording_source = Some(RecordingSource::Microphone);
    settings.insert_method = Some(InsertMethod::PasteWithClipboardRestore);
    settings.output_timing = Some(OutputTiming::AtTheEnd);
    settings.model_idle_unload_secs = model_idle_unload_secs;
    settings.hotkeys = vec![HotkeyBinding {
        id: ShortcutId::new(DICTATE_SHORTCUT_ID),
        modifiers: Vec::new(),
        key: Some(KeyCode::Space),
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

pub(super) struct Harness {
    pub(super) runtime: DictationRuntime,
    hotkeys: Arc<DrivenHotkeys>,
    pub(super) backend: Arc<TrackingBackend>,
    pub(super) store: Arc<TrackingModelStore>,
    events: Receiver<RuntimeEvent>,
}

impl Harness {
    pub(super) fn start() -> Self {
        let catalog = ModelCatalog::new(vec![
            descriptor(PRIMARY_MODEL_ID),
            descriptor(BACKUP_MODEL_ID),
        ])
        .unwrap();
        let store = TrackingModelStore::new(catalog.clone());
        let backend = TrackingBackend::new();
        let hotkeys = DrivenHotkeys::new();
        let audio = Arc::new(FixedAudio);
        let injector = RecordingInjector::new();
        let mut config = RuntimeConfig::bundled().unwrap();
        config.idle_check_ms = ONE_HOUR_MS;
        let (tx, rx) = channel();
        let runtime = DictationRuntime::start_with_overrides(
            RuntimeDeps {
                audio: audio as Arc<dyn AudioSource>,
                system_audio: None,
                injector: injector as Arc<dyn TextInjector>,
                hotkeys: Arc::clone(&hotkeys) as Arc<dyn HotkeySource>,
                models: Arc::clone(&store) as Arc<dyn ModelStore>,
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
                config,
                history: None,
                recordings_dir: None,
                learning: None,
                audio_muter: None,
                sound_cues: None,
            },
            TestOverrides {
                backends: Some(vec![Arc::clone(&backend) as Arc<dyn ModelBackend>]),
                splitter: Some(Arc::new(PassThroughSplitter)),
                clock: Some(FrozenClock::new()),
                ..TestOverrides::default()
            },
            Arc::new(move |event| {
                let _ = tx.send(event.clone());
            }),
        );
        Self {
            runtime,
            hotkeys,
            backend,
            store,
            events: rx,
        }
    }

    pub(super) fn configure_and_wait(&self, setup: DictationSetup) {
        self.runtime.configure(setup);
        self.wait_until("hotkey bindings synced", || {
            !self.hotkeys.list_bindings().unwrap().is_empty()
        });
    }

    pub(super) fn toggle_dictate(&self, ts: u64) {
        self.hotkeys.press(ShortcutState::Pressed, ts);
        self.hotkeys.press(ShortcutState::Released, ts + 10);
    }

    pub(super) fn wait_for(&self, predicate: impl Fn(&RuntimeEvent) -> bool) -> RuntimeEvent {
        let deadline = Instant::now() + EVENT_WAIT;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            assert!(!remaining.is_zero(), "timed out waiting for runtime event");
            let event = self
                .events
                .recv_timeout(remaining)
                .expect("event channel closed");
            if predicate(&event) {
                return event;
            }
        }
    }

    pub(super) fn wait_until(&self, description: &str, condition: impl Fn() -> bool) {
        let deadline = Instant::now() + STATE_WAIT;
        while Instant::now() < deadline {
            if condition() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(condition(), "timed out waiting for {description}");
    }
}
