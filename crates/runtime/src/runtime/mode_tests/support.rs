use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use asr_cloud::CloudAsrConfig;
use asr_local::{ModelBackend, RecognitionTuning};
use audio::AudioConfig;
use dictation_api::{
    BoxStream, HistoryStore, HotkeySource, LlmEngine, ModelStore, SecretStore, TextInjector,
};
use dictation_types::{
    AppError, AppResult, HistoryEntry, HistoryId, HistoryQuery, HistoryStats, HotkeyBinding,
    HotkeyTriggerMode, InsertMethod, KeyCode, Language, Languages, LlmCapability, LlmCaps,
    LlmChunk, LlmRequest, Mode, ModeId, ModelDescriptor, ModelId, ModelKind, OutputTiming,
    PlatformTarget, ProviderId, RecordingSource, SecretString, ShortcutId, ShortcutState,
    UserSettings,
};
use llm_cloud::{CloudLlmConfig, model_facts};
use llm_local::LlmLocalConfig;
use model_store::{LocalModelStore, ModelCatalog, ModelsConfig};
use pipeline::PipelineConfig;

use crate::runtime::llm_tests::fakes::{
    ASR_ENGINE_ID, DICTATE_SHORTCUT_ID, DrivenHotkeys, FixedAudio, LLM_ENGINE_ID,
    PassThroughSplitter, RecordingInjector, StubBackend, TempDir,
};
use crate::runtime::{
    DictationRuntime, DictationSetup, LlmResolver, ModeSetup, RuntimeEvent, TestOverrides,
};
use crate::{RuntimeConfig, RuntimeDeps};

pub(crate) const ASR_MODEL_ID: &str = "asr-test";
pub(crate) const CORRECTION_LLM_ID: &str = "llm-correction";
pub(crate) const TRANSLATION_LLM_ID: &str = "llm-translation";
pub(crate) const TRANSLATE_ONLY_LABELED_LLM_ID: &str = "llm-translate-labeled";
pub(super) const CORRECT_ONLY_LLM_ID: &str = "llm-correct-only";
pub(crate) const CLOUD_LLM_ID: &str = "llm-cloud";
pub(super) const TRANSLATE_SHORTCUT_ID: &str = "translate";
pub(super) const TRANSLATE_MODE_ID: &str = "translate";
const TRANSLATION_PROMPT: &str =
    "Translate the dictated text into {target_language}. Output only the translation.";

fn test_catalog() -> ModelCatalog {
    let asr = ModelDescriptor {
        id: ModelId::new(ASR_MODEL_ID),
        name: "Test ASR".to_owned(),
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
        supported_languages: vec![Language::parse("en").unwrap()],
    };
    let local_llm = |id: &str| ModelDescriptor {
        id: ModelId::new(id),
        name: id.to_owned(),
        kind: ModelKind::Llm,
        engine: ProviderId::new(LLM_ENGINE_ID),
        group: None,
        license: None,
        capabilities: vec![
            LlmCapability::Correct,
            LlmCapability::Translate,
            LlmCapability::Ask,
        ],
        recommended_for: Vec::new(),
        files: Vec::new(),
        provided_by_system: true,
        runs_in_cloud: false,
        named_paths: Vec::new(),
        engine_settings: Vec::new(),
        supported_platforms: PlatformTarget::ALL.to_vec(),
        supported_languages: Vec::new(),
    };
    let translate_only_labeled = ModelDescriptor {
        id: ModelId::new(TRANSLATE_ONLY_LABELED_LLM_ID),
        name: "Labeled Translator".to_owned(),
        kind: ModelKind::Llm,
        engine: ProviderId::new(LLM_ENGINE_ID),
        group: None,
        license: Some("Apache-2.0".to_owned()),
        capabilities: vec![LlmCapability::Translate],
        recommended_for: vec![LlmCapability::Translate],
        files: Vec::new(),
        provided_by_system: true,
        runs_in_cloud: false,
        named_paths: Vec::new(),
        engine_settings: vec![("languageName.ja".to_owned(), "Japanese".to_owned())],
        supported_platforms: PlatformTarget::ALL.to_vec(),
        supported_languages: Vec::new(),
    };
    let correct_only = ModelDescriptor {
        id: ModelId::new(CORRECT_ONLY_LLM_ID),
        name: "Correction Only".to_owned(),
        kind: ModelKind::Llm,
        engine: ProviderId::new(LLM_ENGINE_ID),
        group: None,
        license: None,
        capabilities: vec![LlmCapability::Correct],
        recommended_for: vec![LlmCapability::Correct],
        files: Vec::new(),
        provided_by_system: true,
        runs_in_cloud: false,
        named_paths: Vec::new(),
        engine_settings: Vec::new(),
        supported_platforms: PlatformTarget::ALL.to_vec(),
        supported_languages: Vec::new(),
    };
    let cloud_llm = ModelDescriptor {
        id: ModelId::new(CLOUD_LLM_ID),
        name: "Cloud LLM".to_owned(),
        kind: ModelKind::Llm,
        engine: ProviderId::new("cloud-llm"),
        group: None,
        license: None,
        capabilities: vec![
            LlmCapability::Correct,
            LlmCapability::Translate,
            LlmCapability::Ask,
        ],
        recommended_for: Vec::new(),
        files: Vec::new(),
        provided_by_system: false,
        runs_in_cloud: true,
        named_paths: Vec::new(),
        engine_settings: vec![
            (
                model_facts::PROTOCOL.to_owned(),
                model_facts::PROTOCOL_CHAT_COMPLETIONS_HTTP.to_owned(),
            ),
            (
                model_facts::ENDPOINT.to_owned(),
                "http://127.0.0.1:9/v1/chat/completions".to_owned(),
            ),
            (
                model_facts::SECRET_KEY.to_owned(),
                "cloud_llm.api_key".to_owned(),
            ),
            (
                model_facts::REMOTE_MODEL.to_owned(),
                "remote-translate".to_owned(),
            ),
        ],
        supported_platforms: PlatformTarget::ALL.to_vec(),
        supported_languages: Vec::new(),
    };
    ModelCatalog::new(vec![
        asr,
        local_llm(CORRECTION_LLM_ID),
        local_llm(TRANSLATION_LLM_ID),
        translate_only_labeled,
        correct_only,
        cloud_llm,
    ])
    .unwrap()
}

#[derive(Default)]
pub(crate) struct MemoryHistory {
    entries: Mutex<Vec<HistoryEntry>>,
}

impl MemoryHistory {
    pub(crate) fn snapshot(&self) -> Vec<HistoryEntry> {
        self.entries.lock().unwrap().clone()
    }
}

impl HistoryStore for MemoryHistory {
    fn append(&self, entry: HistoryEntry) -> AppResult<()> {
        self.entries.lock().unwrap().push(entry);
        Ok(())
    }

    fn get(&self, id: &HistoryId) -> AppResult<Option<HistoryEntry>> {
        Ok(self
            .entries
            .lock()
            .unwrap()
            .iter()
            .find(|entry| &entry.id == id)
            .cloned())
    }

    fn update_final_text(
        &self,
        id: &HistoryId,
        final_text: &str,
    ) -> AppResult<Option<HistoryEntry>> {
        let mut entries = self.entries.lock().unwrap();
        let Some(entry) = entries.iter_mut().find(|entry| &entry.id == id) else {
            return Ok(None);
        };
        entry.transcript.final_text = Some(final_text.to_owned());
        entry.character_count = final_text.chars().count();
        Ok(Some(entry.clone()))
    }

    fn search(&self, query: &HistoryQuery) -> AppResult<Vec<HistoryEntry>> {
        let wanted = query.search_text.as_deref().map(str::to_lowercase);
        Ok(self
            .entries
            .lock()
            .unwrap()
            .iter()
            .filter(|entry| query.mode_id.as_ref().is_none_or(|id| &entry.mode_id == id))
            .filter(|entry| {
                wanted.as_ref().is_none_or(|needle| {
                    entry.transcript.raw_text.to_lowercase().contains(needle)
                        || entry
                            .transcript
                            .final_text
                            .as_deref()
                            .is_some_and(|text| text.to_lowercase().contains(needle))
                })
            })
            .cloned()
            .collect())
    }

    fn delete(&self, id: &HistoryId) -> AppResult<bool> {
        let mut entries = self.entries.lock().unwrap();
        let before = entries.len();
        entries.retain(|entry| &entry.id != id);
        Ok(entries.len() < before)
    }

    fn clear(&self) -> AppResult<()> {
        self.entries.lock().unwrap().clear();
        Ok(())
    }

    fn stats(&self) -> AppResult<HistoryStats> {
        Ok(HistoryStats::default())
    }

    fn prune_expired_audio(&self, _cutoff_timestamp_ms: u64) -> AppResult<usize> {
        Ok(0)
    }

    fn prune_expired_entries(&self, _cutoff_timestamp_ms: u64) -> AppResult<usize> {
        Ok(0)
    }
}

#[derive(Default)]
pub(crate) struct EmptySecretStore;

impl SecretStore for EmptySecretStore {
    fn get_secret(&self, _key: &str) -> AppResult<Option<SecretString>> {
        Ok(None)
    }

    fn set_secret(&self, _key: &str, _secret: SecretString) -> AppResult<()> {
        Ok(())
    }

    fn delete_secret(&self, _key: &str) -> AppResult<bool> {
        Ok(false)
    }
}

pub(super) enum ScriptedBehavior {
    Reply(String),
    Fail(AppError),
    Empty,
    HangUntilInterrupt,
}

pub(super) struct ScriptedLlm {
    behavior: Mutex<ScriptedBehavior>,
    calls: Mutex<Vec<LlmRequest>>,
    interrupted: AtomicBool,
}

impl ScriptedLlm {
    pub(super) fn new(behavior: ScriptedBehavior) -> Arc<Self> {
        Arc::new(Self {
            behavior: Mutex::new(behavior),
            calls: Mutex::new(Vec::new()),
            interrupted: AtomicBool::new(false),
        })
    }

    pub(super) fn set_behavior(&self, behavior: ScriptedBehavior) {
        *self.behavior.lock().unwrap() = behavior;
        self.interrupted.store(false, Ordering::SeqCst);
    }

    pub(super) fn calls(&self) -> Vec<LlmRequest> {
        self.calls.lock().unwrap().clone()
    }
}

impl LlmEngine for ScriptedLlm {
    fn id(&self) -> ProviderId {
        ProviderId::new(LLM_ENGINE_ID)
    }

    fn capabilities(&self) -> LlmCaps {
        LlmCaps::new(true, true)
    }

    fn interrupt(&self) {
        self.interrupted.store(true, Ordering::SeqCst);
    }

    fn complete(&self, req: LlmRequest) -> AppResult<BoxStream<'_, AppResult<LlmChunk>>> {
        self.calls.lock().unwrap().push(req);
        match &*self.behavior.lock().unwrap() {
            ScriptedBehavior::Reply(text) => {
                Ok(Box::new(std::iter::once(Ok(LlmChunk::text(text.clone())))))
            }
            ScriptedBehavior::Fail(error) => Err(error.clone()),
            ScriptedBehavior::Empty => Ok(Box::new(std::iter::once(Ok(LlmChunk::text("   "))))),
            ScriptedBehavior::HangUntilInterrupt => {
                while !self.interrupted.load(Ordering::SeqCst) {
                    thread::sleep(Duration::from_millis(1));
                }
                Err(AppError::cancelled("interrupted"))
            }
        }
    }
}

pub(super) struct DualSetupOptions<'a> {
    pub(super) dictate_trigger: HotkeyTriggerMode,
    pub(super) translate_trigger: HotkeyTriggerMode,
    pub(super) output_timing: OutputTiming,
    pub(super) correction_llm: Option<&'a str>,
    pub(super) correction_prompt: Option<&'a str>,
    pub(super) translate_target: Option<&'a str>,
    pub(super) translate_llm: Option<&'a str>,
    pub(super) translate_insert: Option<InsertMethod>,
}

pub(super) fn dual_shortcut_setup(options: DualSetupOptions<'_>) -> DictationSetup {
    let mut settings = UserSettings::new(Languages::parse("en").unwrap());
    settings.history_enabled = true;
    settings.asr_model_id = Some(ModelId::new(ASR_MODEL_ID));
    settings.llm_model_id = options.correction_llm.map(ModelId::new);
    settings.recording_source = Some(RecordingSource::Microphone);
    settings.insert_method = Some(InsertMethod::CopyOnly);
    settings.output_timing = Some(options.output_timing);
    settings.hotkeys = vec![
        HotkeyBinding {
            id: ShortcutId::new(DICTATE_SHORTCUT_ID),
            modifiers: Vec::new(),
            key: Some(KeyCode::Function(1)),
            trigger_mode: options.dictate_trigger,
            mode_id: None,
        },
        HotkeyBinding {
            id: ShortcutId::new(TRANSLATE_SHORTCUT_ID),
            modifiers: Vec::new(),
            key: Some(KeyCode::Function(2)),
            trigger_mode: options.translate_trigger,
            mode_id: Some(ModeId::new(TRANSLATE_MODE_ID)),
        },
    ];
    let mut mode = Mode::with_llm(
        ModeId::new(TRANSLATE_MODE_ID),
        "Translate",
        TRANSLATION_PROMPT,
    );
    mode.target_language = options
        .translate_target
        .map(|tag| Language::parse(tag).unwrap());
    mode.insert_method = options.translate_insert;
    DictationSetup {
        settings,
        fillers: None,
        terms: Vec::new(),
        correction_prompt: options.correction_prompt.map(str::to_owned),
        correction_dictionary_template: None,
        modes: vec![ModeSetup {
            mode,
            dictionary_template: None,
            llm_model_id: options.translate_llm.map(ModelId::new),
            required_capability: Some(dictation_types::LlmCapability::Translate),
        }],
        cloud_asrs: Vec::new(),
        custom_llms: Vec::new(),
        learning_enabled: false,
    }
}

const EVENT_WAIT: Duration = Duration::from_secs(4);

pub(crate) fn wait_for<T>(
    rx: &Receiver<RuntimeEvent>,
    mut pick: impl FnMut(RuntimeEvent) -> Option<T>,
) -> T {
    loop {
        let event = rx
            .recv_timeout(EVENT_WAIT)
            .expect("timed out waiting for runtime event");
        if let Some(found) = pick(event) {
            return found;
        }
    }
}

pub(super) type ModeHarness = (
    TempDir,
    DictationRuntime,
    Arc<DrivenHotkeys>,
    Arc<RecordingInjector>,
    Arc<MemoryHistory>,
    Receiver<RuntimeEvent>,
);

pub(crate) fn start_harness(
    label: &str,
    spoken: &str,
    pipeline_config: PipelineConfig,
    llm_resolver: Option<LlmResolver>,
    secrets: Option<Arc<dyn SecretStore>>,
) -> ModeHarness {
    let dir = TempDir::new(label);
    let catalog = test_catalog();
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
    let injector = RecordingInjector::new();
    let history = Arc::new(MemoryHistory::default());
    let backend: Arc<dyn ModelBackend> = Arc::new(StubBackend {
        text: spoken.to_owned(),
        loads: Arc::new(AtomicUsize::new(0)),
    });
    let deps = RuntimeDeps {
        audio: Arc::new(FixedAudio),
        system_audio: None,
        injector: Arc::clone(&injector) as Arc<dyn TextInjector>,
        hotkeys: Arc::clone(&hotkeys) as Arc<dyn HotkeySource>,
        models: models as Arc<dyn ModelStore>,
        secrets,
        catalog,
        workers: BTreeMap::new(),
        llm_helpers: BTreeMap::new(),
        llm_config: LlmLocalConfig::bundled().unwrap(),
        cloud_llm_config: CloudLlmConfig::bundled().unwrap(),
        cloud_config: CloudAsrConfig::bundled().unwrap(),
        pipeline_config,
        audio_config: AudioConfig::bundled().unwrap(),
        recognition: RecognitionTuning::bundled().unwrap(),
        config: RuntimeConfig::bundled().unwrap(),
        history: Some(Arc::clone(&history) as Arc<dyn HistoryStore>),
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
            llm_resolver,
            ..TestOverrides::default()
        },
        Arc::new(move |event| {
            let _ = tx.send(event.clone());
        }),
    );
    (dir, runtime, hotkeys, injector, history, rx)
}

pub(crate) fn toggle_shortcut(
    hotkeys: &DrivenHotkeys,
    id: &str,
    rx: &Receiver<RuntimeEvent>,
    base_ms: u64,
) {
    hotkeys.press_id(id, ShortcutState::Pressed, base_ms);
    hotkeys.press_id(id, ShortcutState::Released, base_ms + 1);
    wait_for(rx, |event| match event {
        RuntimeEvent::Listening(_) => Some(()),
        RuntimeEvent::Failed(err) => panic!("unexpected runtime failure: {err}"),
        RuntimeEvent::ModeNotReady {
            mode,
            reason,
            unavailable,
            detail,
        } => {
            panic!("unexpected mode not ready for {mode}: {reason:?} ({unavailable:?}, {detail:?})")
        }
        _ => None,
    });
    hotkeys.press_id(id, ShortcutState::Pressed, base_ms + 2);
    hotkeys.press_id(id, ShortcutState::Released, base_ms + 3);
}
