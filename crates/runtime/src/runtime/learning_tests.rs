use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use asr_cloud::CloudAsrConfig;
use asr_local::{ModelBackend, RecognitionTuning};
use audio::AudioConfig;
use dictation_api::{
    Clock, HistoryStore, HotkeySource, LearningStore, LlmEngine, ModelStore, TextInjector,
};
use dictation_types::{
    AppError, AppResult, HotkeyBinding, HotkeyTriggerMode, InjectionWarning, InsertMethod,
    InsertOutcome, KeyCode, Language, Languages, LearningSource, LearningStatus, LlmCapability,
    ModelDescriptor, ModelId, ModelKind, OutputTiming, PasteRead, PlatformTarget, ProviderId,
    RecordingSource, ShortcutId, ShortcutState, Term, UserSettings,
};
use llm_cloud::CloudLlmConfig;
use llm_local::LlmLocalConfig;
use model_store::{LocalModelStore, ModelCatalog, ModelsConfig};
use pipeline::{PipelineConfig, PipelineEvent};
use storage::{HistoryFile, LearningFile};

use super::llm_tests::fakes::{
    ASR_ENGINE_ID, DICTATE_SHORTCUT_ID, DrivenHotkeys, FixedAudio, LLM_ENGINE_ID,
    PassThroughSplitter, RecordingLlm, StubBackend, TempDir,
};
use super::{
    DictationRuntime, DictationSetup, MS_PER_SECOND, RuntimeEvent, SECONDS_PER_DAY, TestOverrides,
};
use crate::{RuntimeConfig, RuntimeDeps};

const ASR_MODEL_ID: &str = "asr-learn";
const LLM_MODEL_ID: &str = "llm-learn";

fn day_ms() -> u64 {
    SECONDS_PER_DAY * MS_PER_SECOND
}

struct StepClock(AtomicU64);

impl StepClock {
    fn new(now_ms: u64) -> Self {
        Self(AtomicU64::new(now_ms))
    }

    fn set(&self, now_ms: u64) {
        self.0.store(now_ms, Ordering::SeqCst);
    }
}

impl Clock for StepClock {
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }

    fn monotonic_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

struct ConfigurableInjector {
    outcome: std::sync::Mutex<AppResult<InsertOutcome>>,
    warning: std::sync::Mutex<Option<InjectionWarning>>,
}

impl ConfigurableInjector {
    fn ok(outcome: InsertOutcome) -> Self {
        Self {
            outcome: std::sync::Mutex::new(Ok(outcome)),
            warning: std::sync::Mutex::new(None),
        }
    }

    fn set_result(&self, result: AppResult<InsertOutcome>) {
        *self.outcome.lock().unwrap() = result;
    }

    fn set_warning(&self, warning: Option<InjectionWarning>) {
        *self.warning.lock().unwrap() = warning;
    }
}

impl TextInjector for ConfigurableInjector {
    fn insert(&self, _text: &str, method: InsertMethod) -> AppResult<InsertOutcome> {
        if method == InsertMethod::CopyOnly {
            let mut outcome = InsertOutcome::success(InsertMethod::CopyOnly);
            outcome.warning = self.warning.lock().unwrap().clone();
            return Ok(outcome);
        }
        let mut guard = self.outcome.lock().unwrap();
        match &*guard {
            Ok(outcome) => {
                let mut cloned = outcome.clone();
                if cloned.warning.is_none() {
                    cloned.warning = self.warning.lock().unwrap().clone();
                }
                Ok(cloned)
            }
            Err(err) => {
                let err = err.clone();
                *guard = Err(err.clone());
                Err(err)
            }
        }
    }

    fn check_injection_warning(&self) -> Option<InjectionWarning> {
        self.warning.lock().unwrap().clone()
    }
}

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
    let llm = ModelDescriptor {
        id: ModelId::new(LLM_MODEL_ID),
        name: "Test LLM".to_owned(),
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
    ModelCatalog::new(vec![asr, llm]).unwrap()
}

fn setup(learning_enabled: bool, terms: Vec<Term>) -> DictationSetup {
    let mut settings = UserSettings::new(Languages::parse("en").unwrap());
    settings.history_enabled = true;
    settings.asr_model_id = Some(ModelId::new(ASR_MODEL_ID));
    settings.llm_model_id = Some(ModelId::new(LLM_MODEL_ID));
    settings.recording_source = Some(RecordingSource::Microphone);
    settings.insert_method = Some(InsertMethod::PasteWithClipboardRestore);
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
        terms,
        correction_prompt: Some("Fix mistakes.".to_owned()),
        correction_dictionary_template: None,
        modes: Vec::new(),
        cloud_asrs: Vec::new(),
        custom_llms: Vec::new(),
        learning_enabled,
    }
}

const EVENT_WAIT: Duration = Duration::from_secs(4);

fn wait_for(rx: &Receiver<RuntimeEvent>, mut predicate: impl FnMut(&RuntimeEvent) -> bool) {
    loop {
        let event = rx
            .recv_timeout(EVENT_WAIT)
            .expect("timed out waiting for runtime event");
        if predicate(&event) {
            return;
        }
    }
}

fn run_one_dictation(hotkeys: &DrivenHotkeys, rx: &Receiver<RuntimeEvent>, step: u64) {
    let base_ms = step * MS_PER_SECOND;
    hotkeys.press(ShortcutState::Pressed, base_ms);
    hotkeys.press(ShortcutState::Released, base_ms + 1);
    wait_for(rx, |event| matches!(event, RuntimeEvent::Listening(_)));

    hotkeys.press(ShortcutState::Pressed, base_ms + 2);
    hotkeys.press(ShortcutState::Released, base_ms + 3);
    wait_for(rx, |event| {
        matches!(
            event,
            RuntimeEvent::Dictation(PipelineEvent::Completed { .. })
        )
    });
}

#[test]
fn signal_a_learns_across_days_respects_blocked_conditions_and_links_history() {
    let dir = TempDir::new("learning-signal-a");
    let catalog = test_catalog();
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
    let learning = Arc::new(LearningFile::open(&dir.0.join("learning.db")).unwrap());
    let day_one = day_ms() + MS_PER_SECOND;
    let day_two = day_ms() * 2 + MS_PER_SECOND;
    let clock = Arc::new(StepClock::new(day_one));
    let hotkeys = DrivenHotkeys::new();

    let mut read_paste = InsertOutcome::success(InsertMethod::PasteWithClipboardRestore);
    read_paste.paste_read = Some(PasteRead::Read);
    let injector = Arc::new(ConfigurableInjector::ok(read_paste.clone()));

    let llm = RecordingLlm::replying("we deploy on Kubernetes daily");
    let backend: Arc<dyn ModelBackend> = Arc::new(StubBackend {
        text: "we deploy on kubernetis daily".to_owned(),
        loads: Arc::new(AtomicUsize::new(0)),
    });
    let (tx, rx) = channel();

    let mut config = RuntimeConfig::bundled().unwrap();
    config.learning.min_occurrences = 2;
    config.learning.min_distinct_days = 2;

    let deps = RuntimeDeps {
        audio: Arc::new(FixedAudio),
        system_audio: None,
        injector: Arc::clone(&injector) as Arc<dyn TextInjector>,
        hotkeys: Arc::clone(&hotkeys) as Arc<dyn HotkeySource>,
        models: models as Arc<dyn ModelStore>,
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
        history: Some(Arc::clone(&history) as Arc<dyn HistoryStore>),
        recordings_dir: None,
        learning: Some(Arc::clone(&learning) as Arc<dyn LearningStore>),
        audio_muter: None,
        sound_cues: None,
    };

    let runtime = DictationRuntime::start_with_overrides(
        deps,
        TestOverrides {
            backends: Some(vec![backend]),
            splitter: Some(Arc::new(PassThroughSplitter)),
            llm_resolver: Some(Arc::new(move |_| {
                Some(Arc::clone(&llm) as Arc<dyn LlmEngine>)
            })),
            clock: Some(Arc::clone(&clock) as Arc<dyn Clock>),
            ..TestOverrides::default()
        },
        Arc::new(move |event| {
            let _ = tx.send(event.clone());
        }),
    );

    let mut step = 1u64;

    runtime.configure(setup(false, Vec::new()));
    wait_for(&rx, |event| matches!(event, RuntimeEvent::ModelLoaded(_)));
    run_one_dictation(&hotkeys, &rx, step);
    step += 1;
    assert_eq!(learning.count_all().unwrap(), 0);

    runtime.configure(setup(true, Vec::new()));
    let mut unread = InsertOutcome::success(InsertMethod::PasteWithClipboardRestore);
    unread.paste_read = Some(PasteRead::Unread);
    injector.set_result(Ok(unread));
    run_one_dictation(&hotkeys, &rx, step);
    step += 1;
    assert_eq!(learning.count_all().unwrap(), 0);

    injector.set_result(Err(AppError::injection("paste blocked")));
    run_one_dictation(&hotkeys, &rx, step);
    step += 1;
    assert_eq!(learning.count_all().unwrap(), 0);

    injector.set_result(Ok(read_paste));
    injector.set_warning(Some(InjectionWarning::SecureInputActive));
    run_one_dictation(&hotkeys, &rx, step);
    step += 1;
    assert_eq!(learning.count_all().unwrap(), 0);

    injector.set_warning(None);
    run_one_dictation(&hotkeys, &rx, step);
    step += 1;
    let after_first = learning.list(None).unwrap();
    assert_eq!(after_first.len(), 1);
    assert_eq!(after_first[0].misheard, "kubernetis");
    assert_eq!(after_first[0].canonical, "Kubernetes");
    assert_eq!(
        after_first[0].language,
        Some(Language::parse("en").unwrap())
    );
    assert_eq!(after_first[0].source, LearningSource::LlmCorrection);
    assert_eq!(after_first[0].count, 1);
    assert_eq!(after_first[0].distinct_days, 1);
    assert_eq!(after_first[0].status, LearningStatus::Observing);
    let linked_history = after_first[0].history_id.as_ref().unwrap();
    assert!(history.get(linked_history).unwrap().is_some());

    clock.set(day_two);
    run_one_dictation(&hotkeys, &rx, step);
    let pending = learning.list(Some(LearningStatus::Pending)).unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].count, 2);
    assert_eq!(pending[0].distinct_days, 2);
}
