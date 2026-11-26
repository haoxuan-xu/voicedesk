use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use asr_cloud::CloudAsrConfig;
use asr_local::{ModelBackend, RecognitionTuning};
use audio::AudioConfig;
use dictation_api::{
    AudioSource, BoxStream, HistoryStore, HotkeySource, LlmEngine, ModelStore, ShortcutListener,
    TextInjector,
};
use dictation_types::{
    AppError, AppResult, HistoryEntry, HistoryId, HistoryQuery, HistoryStats, HotkeyBinding,
    HotkeyNotice, HotkeyTriggerMode, InsertMethod, InsertOutcome, KeyCode, Language, Languages,
    LlmCapability, LlmCaps, LlmChunk, LlmRequest, Mode, ModeId, ModelDescriptor, ModelId,
    ModelKind, ModifierKey, OutputTiming, PlatformTarget, ProviderId, RecordingSource,
    ShortcutEvent, ShortcutId, ShortcutState, UserSettings,
};
use llm_cloud::CloudLlmConfig;
use llm_local::LlmLocalConfig;
use model_store::{LocalModelStore, ModelCatalog, ModelsConfig};
use pipeline::{PipelineConfig, PipelineEvent};

use super::llm_tests::fakes::{
    ASR_ENGINE_ID, DICTATE_SHORTCUT_ID, FixedAudio, LLM_ENGINE_ID, PassThroughSplitter,
    StubBackend, TempDir,
};
use super::{
    DictationRuntime, DictationSetup, LlmResolver, ModeSetup, RuntimeEvent, TestOverrides,
};
use crate::{RuntimeConfig, RuntimeDeps, ShortcutRecoveryConfig};

const ASR_MODEL_ID: &str = "asr-mode-supervisor-test";
const TRANSLATE_LLM_ID: &str = "llm-mode-supervisor-translate";
const TRANSLATE_SHORTCUT_ID: &str = "translate";
const TRANSLATE_MODE_ID: &str = "translate";

struct FixedLlm(String);

impl LlmEngine for FixedLlm {
    fn id(&self) -> ProviderId {
        ProviderId::new(LLM_ENGINE_ID)
    }
    fn capabilities(&self) -> LlmCaps {
        LlmCaps::new(true, false)
    }
    fn complete(&self, _req: LlmRequest) -> AppResult<BoxStream<'static, AppResult<LlmChunk>>> {
        Ok(Box::new(std::iter::once(Ok(LlmChunk::text(
            self.0.clone(),
        )))))
    }
}

#[derive(Default)]
struct MemoryHistory(Mutex<Vec<HistoryEntry>>);

impl MemoryHistory {
    fn mode_ids(&self) -> Vec<String> {
        self.0
            .lock()
            .unwrap()
            .iter()
            .map(|e| e.mode_id.as_str().to_owned())
            .collect()
    }
}

impl HistoryStore for MemoryHistory {
    fn append(&self, entry: HistoryEntry) -> AppResult<()> {
        self.0.lock().unwrap().push(entry);
        Ok(())
    }
    fn get(&self, _id: &HistoryId) -> AppResult<Option<HistoryEntry>> {
        Ok(None)
    }
    fn update_final_text(&self, _: &HistoryId, _: &str) -> AppResult<Option<HistoryEntry>> {
        Ok(None)
    }
    fn search(&self, _query: &HistoryQuery) -> AppResult<Vec<HistoryEntry>> {
        Ok(self.0.lock().unwrap().clone())
    }
    fn delete(&self, _id: &HistoryId) -> AppResult<bool> {
        Ok(false)
    }
    fn clear(&self) -> AppResult<()> {
        self.0.lock().unwrap().clear();
        Ok(())
    }
    fn stats(&self) -> AppResult<HistoryStats> {
        Ok(HistoryStats::default())
    }
    fn prune_expired_audio(&self, _older_than_ms: u64) -> AppResult<usize> {
        Ok(0)
    }
    fn prune_expired_entries(&self, _older_than_ms: u64) -> AppResult<usize> {
        Ok(0)
    }
}

struct GateInjector {
    block_next: AtomicBool,
    entered: Sender<()>,
    release: Mutex<Receiver<()>>,
    inserted: Mutex<Vec<String>>,
}

impl GateInjector {
    fn new(block_initially: bool) -> (Arc<Self>, Receiver<()>, Sender<()>) {
        let (entered, entered_rx) = channel();
        let (release_tx, release) = channel();
        let injector = Arc::new(Self {
            block_next: AtomicBool::new(block_initially),
            entered,
            release: Mutex::new(release),
            inserted: Mutex::new(Vec::new()),
        });
        (injector, entered_rx, release_tx)
    }

    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.inserted.lock().unwrap())
    }
}

impl TextInjector for GateInjector {
    fn insert(&self, text: &str, method: InsertMethod) -> AppResult<InsertOutcome> {
        if self.block_next.swap(false, Ordering::SeqCst) {
            let _ = self.entered.send(());
            let _ = self.release.lock().unwrap().recv();
        }
        self.inserted.lock().unwrap().push(text.to_owned());
        Ok(InsertOutcome::success(method))
    }
}

struct ModeHotkeys {
    bindings: Mutex<Vec<HotkeyBinding>>,
    listener: Mutex<Option<ShortcutListener>>,
    listening: AtomicBool,
    listen_calls: AtomicUsize,
    outcomes: Mutex<VecDeque<AppResult<()>>>,
    notified: Sender<usize>,
}

impl ModeHotkeys {
    fn new() -> (Arc<Self>, Receiver<usize>) {
        let (notified, rx) = channel();
        let hotkeys = Arc::new(Self {
            bindings: Mutex::new(Vec::new()),
            listener: Mutex::new(None),
            listening: AtomicBool::new(false),
            listen_calls: AtomicUsize::new(0),
            outcomes: Mutex::new(VecDeque::new()),
            notified,
        });
        (hotkeys, rx)
    }

    fn simulate_watching_stopped(&self) {
        self.listening.store(false, Ordering::SeqCst);
        if let Some(listener) = self.listener.lock().unwrap().as_mut() {
            listener(HotkeyNotice::WatchingStopped);
        }
    }

    fn tap(&self, binding_id: &str, ts: &mut u64) {
        for state in [ShortcutState::Pressed, ShortcutState::Released] {
            let at = *ts;
            *ts += 1;
            if self.listening.load(Ordering::SeqCst)
                && let Some(listener) = self.listener.lock().unwrap().as_mut()
            {
                listener(HotkeyNotice::Shortcut(ShortcutEvent {
                    binding_id: ShortcutId::new(binding_id),
                    state,
                    timestamp_ms: at,
                }));
            }
        }
    }
}

impl HotkeySource for ModeHotkeys {
    fn register(&self, binding: HotkeyBinding) -> AppResult<()> {
        let mut bindings = self.bindings.lock().unwrap();
        bindings.retain(|existing| existing.id != binding.id);
        bindings.push(binding);
        Ok(())
    }
    fn unregister(&self, id: &ShortcutId) -> AppResult<bool> {
        let mut bindings = self.bindings.lock().unwrap();
        let before = bindings.len();
        bindings.retain(|existing| &existing.id != id);
        Ok(bindings.len() != before)
    }
    fn clear(&self) -> AppResult<()> {
        self.bindings.lock().unwrap().clear();
        Ok(())
    }
    fn list_bindings(&self) -> AppResult<Vec<HotkeyBinding>> {
        Ok(self.bindings.lock().unwrap().clone())
    }
    fn listen(&self, listener: ShortcutListener) -> AppResult<()> {
        let attempt = self.listen_calls.fetch_add(1, Ordering::SeqCst) + 1;
        let outcome = self.outcomes.lock().unwrap().pop_front().unwrap_or(Ok(()));
        let ok = outcome.is_ok();
        *self.listener.lock().unwrap() = ok.then_some(listener);
        self.listening.store(ok, Ordering::SeqCst);
        let _ = self.notified.send(attempt);
        outcome
    }
    fn stop_listening(&self) -> AppResult<()> {
        *self.listener.lock().unwrap() = None;
        self.listening.store(false, Ordering::SeqCst);
        Ok(())
    }
}

fn dual_setup(translate_override: Option<HotkeyBinding>) -> DictationSetup {
    let mut settings = UserSettings::new(Languages::parse("en").unwrap());
    settings.history_enabled = true;
    settings.asr_model_id = Some(ModelId::new(ASR_MODEL_ID));
    settings.recording_source = Some(RecordingSource::Microphone);
    settings.insert_method = Some(InsertMethod::SimulatedTyping);
    settings.output_timing = Some(OutputTiming::AtTheEnd);
    let translate = translate_override.unwrap_or_else(|| {
        HotkeyBinding::combination(
            ShortcutId::new(TRANSLATE_SHORTCUT_ID),
            Vec::new(),
            KeyCode::Function(2),
            HotkeyTriggerMode::ToggleOnPress,
        )
        .with_mode(ModeId::new(TRANSLATE_MODE_ID))
    });
    settings.hotkeys = vec![
        HotkeyBinding::combination(
            ShortcutId::new(DICTATE_SHORTCUT_ID),
            Vec::new(),
            KeyCode::Function(1),
            HotkeyTriggerMode::ToggleOnPress,
        ),
        translate,
    ];
    let mut mode = Mode::with_llm(
        ModeId::new(TRANSLATE_MODE_ID),
        "Translate",
        "Translate into {target_language}.",
    );
    mode.target_language = Some(Language::parse("fr").unwrap());
    DictationSetup {
        settings,
        fillers: None,
        terms: Vec::new(),
        correction_prompt: None,
        correction_dictionary_template: None,
        modes: vec![ModeSetup {
            mode,
            dictionary_template: None,
            llm_model_id: Some(ModelId::new(TRANSLATE_LLM_ID)),
            required_capability: Some(dictation_types::LlmCapability::Translate),
        }],
        cloud_asrs: Vec::new(),
        custom_llms: Vec::new(),
        learning_enabled: false,
    }
}

fn local_descriptor(id: &str, kind: ModelKind, engine: &str) -> ModelDescriptor {
    ModelDescriptor {
        id: ModelId::new(id),
        name: id.to_owned(),
        kind,
        engine: ProviderId::new(engine),
        group: None,
        license: None,
        capabilities: if kind == ModelKind::Llm {
            vec![LlmCapability::Correct, LlmCapability::Translate]
        } else {
            Vec::new()
        },
        recommended_for: Vec::new(),
        files: Vec::new(),
        provided_by_system: true,
        runs_in_cloud: false,
        named_paths: Vec::new(),
        engine_settings: if kind == ModelKind::Asr {
            vec![
                ("sampleRateHz".to_owned(), "16000".to_owned()),
                ("languageMixing".to_owned(), "one".to_owned()),
            ]
        } else {
            Vec::new()
        },
        supported_platforms: PlatformTarget::ALL.to_vec(),
        supported_languages: if kind == ModelKind::Asr {
            vec![Language::parse("en").unwrap()]
        } else {
            Vec::new()
        },
    }
}

struct DualHarness {
    _dir: TempDir,
    runtime: Arc<DictationRuntime>,
    hotkeys: Arc<ModeHotkeys>,
    listen_rx: Receiver<usize>,
    history: Arc<MemoryHistory>,
    rx: Receiver<RuntimeEvent>,
}

fn start_dual_runtime(label: &str, injector: Arc<dyn TextInjector>) -> DualHarness {
    let dir = TempDir::new(label);
    let catalog = ModelCatalog::new(vec![
        local_descriptor(ASR_MODEL_ID, ModelKind::Asr, ASR_ENGINE_ID),
        local_descriptor(TRANSLATE_LLM_ID, ModelKind::Llm, LLM_ENGINE_ID),
    ])
    .unwrap();
    let models = Arc::new(
        LocalModelStore::new(
            catalog.clone(),
            dir.0.join("models"),
            &ModelsConfig::bundled().unwrap().download,
            Vec::new(),
        )
        .unwrap(),
    );
    let (hotkeys, listen_rx) = ModeHotkeys::new();
    let history = Arc::new(MemoryHistory::default());
    let llm_resolver: LlmResolver = Arc::new(|id| {
        (id.as_str() == TRANSLATE_LLM_ID)
            .then(|| Arc::new(FixedLlm("bonjour".to_owned())) as Arc<dyn LlmEngine>)
    });
    let mut config = RuntimeConfig::bundled().unwrap();
    config.shortcut_recovery = ShortcutRecoveryConfig {
        initial_delay_ms: 30,
        max_delay_ms: 60,
    };
    let (tx, rx) = channel();
    let runtime = DictationRuntime::start_with_overrides(
        RuntimeDeps {
            audio: Arc::new(FixedAudio) as Arc<dyn AudioSource>,
            system_audio: None,
            injector,
            hotkeys: Arc::clone(&hotkeys) as Arc<dyn HotkeySource>,
            models: Arc::clone(&models) as Arc<dyn ModelStore>,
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
            learning: None,
            audio_muter: None,
            sound_cues: None,
        },
        TestOverrides {
            backends: Some(vec![Arc::new(StubBackend {
                text: "hello".to_owned(),
                loads: Arc::new(AtomicUsize::new(0)),
            }) as Arc<dyn ModelBackend>]),
            splitter: Some(Arc::new(PassThroughSplitter)),
            llm_resolver: Some(llm_resolver),
            ..TestOverrides::default()
        },
        Arc::new(move |event| drop(tx.send(event.clone()))),
    );
    DualHarness {
        _dir: dir,
        runtime: Arc::new(runtime),
        hotkeys,
        listen_rx,
        history,
        rx,
    }
}

fn wait_for<T>(rx: &Receiver<T>, predicate: impl Fn(&T) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(4);
    while Instant::now() < deadline {
        let left = deadline.saturating_duration_since(Instant::now());
        if predicate(&rx.recv_timeout(left).expect("timed out waiting")) {
            return;
        }
    }
    panic!("expected signal did not arrive");
}

fn complete_toggle(
    hotkeys: &ModeHotkeys,
    rx: &Receiver<RuntimeEvent>,
    binding_id: &str,
    expect_mode: bool,
    ts: &mut u64,
) {
    hotkeys.tap(binding_id, ts);
    wait_for(rx, |ev| matches!(ev, RuntimeEvent::Listening(_)));
    hotkeys.tap(binding_id, ts);
    wait_for(
        rx,
        |ev| matches!(ev, RuntimeEvent::Dictation(PipelineEvent::Completed { outcome }) if outcome.mode_applied == expect_mode),
    );
}

#[test]
fn watching_stopped_auto_recovers_both_dictate_and_translate_mode_shortcuts() {
    let (injector, _entered_rx, _release_tx) = GateInjector::new(false);
    let h = start_dual_runtime(
        "mode-supervisor-auto-recover",
        Arc::clone(&injector) as Arc<dyn TextInjector>,
    );
    h.runtime.configure(dual_setup(None));
    wait_for(&h.rx, |ev| matches!(ev, RuntimeEvent::ModelLoaded(_)));
    wait_for(&h.listen_rx, |&n| n >= 1);
    assert_eq!(h.hotkeys.list_bindings().unwrap().len(), 2);

    h.hotkeys
        .outcomes
        .lock()
        .unwrap()
        .extend([Err(AppError::hotkey("hook temporarily lost")), Ok(())]);
    h.hotkeys.simulate_watching_stopped();
    wait_for(&h.rx, |ev| matches!(ev, RuntimeEvent::ShortcutsStopped));
    wait_for(&h.listen_rx, |&n| n > 2);
    assert!(h.hotkeys.listening.load(Ordering::SeqCst));
    assert_eq!(h.hotkeys.list_bindings().unwrap().len(), 2);

    let mut ts = 0;
    complete_toggle(&h.hotkeys, &h.rx, TRANSLATE_SHORTCUT_ID, true, &mut ts);
    complete_toggle(&h.hotkeys, &h.rx, DICTATE_SHORTCUT_ID, false, &mut ts);
    assert_eq!(injector.take(), vec!["bonjour", " hello"]);
    assert_eq!(h.history.mode_ids(), vec!["translate", "dictation"]);
}

#[test]
fn pause_rebind_and_resume_translate_shortcut_during_processing_does_not_deadlock() {
    let (injector, entered_rx, release_tx) = GateInjector::new(true);
    let h = start_dual_runtime(
        "mode-supervisor-pause-during-translate",
        Arc::clone(&injector) as Arc<dyn TextInjector>,
    );
    h.runtime.configure(dual_setup(None));
    wait_for(&h.rx, |ev| matches!(ev, RuntimeEvent::ModelLoaded(_)));
    wait_for(&h.listen_rx, |&n| n >= 1);

    let mut ts = 0;
    h.hotkeys.tap(TRANSLATE_SHORTCUT_ID, &mut ts);
    wait_for(&h.rx, |ev| matches!(ev, RuntimeEvent::Listening(_)));
    h.hotkeys.tap(TRANSLATE_SHORTCUT_ID, &mut ts);
    wait_for(&entered_rx, |_| true);

    let rebound_translate = HotkeyBinding::standalone_modifier(
        ShortcutId::new(TRANSLATE_SHORTCUT_ID),
        ModifierKey::RightAlt,
        HotkeyTriggerMode::ToggleOnPress,
    )
    .with_mode(ModeId::new(TRANSLATE_MODE_ID));
    let (done_tx, done_rx) = channel();
    let rt = Arc::clone(&h.runtime);
    let hk = Arc::clone(&h.hotkeys);
    let rebound = rebound_translate.clone();
    std::thread::spawn(move || {
        rt.pause_shortcuts().unwrap();
        assert!(!hk.listening.load(Ordering::SeqCst));
        rt.configure(dual_setup(Some(rebound)));
        rt.resume_shortcuts().unwrap();
        assert!(hk.listening.load(Ordering::SeqCst));
        let _ = done_tx.send(());
    });

    let finished_before_insert = done_rx.recv_timeout(Duration::from_secs(1)).is_ok();
    let _ = release_tx.send(());
    assert!(
        finished_before_insert,
        "pausing and rebinding translate shortcut must not wait on processing worker"
    );
    assert!(
        h.hotkeys
            .list_bindings()
            .unwrap()
            .contains(&rebound_translate)
    );

    wait_for(
        &h.rx,
        |ev| matches!(ev, RuntimeEvent::Dictation(PipelineEvent::Completed { outcome }) if outcome.mode_applied),
    );
    assert_eq!(injector.take(), vec!["bonjour"]);
    assert_eq!(h.history.mode_ids(), vec!["translate"]);

    h.hotkeys.tap(TRANSLATE_SHORTCUT_ID, &mut ts);
    wait_for(&h.rx, |ev| matches!(ev, RuntimeEvent::Listening(_)));
    h.runtime.pause_shortcuts().unwrap();
    wait_for(&h.rx, |ev| {
        matches!(ev, RuntimeEvent::Dictation(PipelineEvent::Cancelled { .. }))
    });
    h.runtime.resume_shortcuts().unwrap();

    complete_toggle(&h.hotkeys, &h.rx, DICTATE_SHORTCUT_ID, false, &mut ts);
    assert_eq!(injector.take(), vec![" hello"]);
    assert_eq!(h.history.mode_ids(), vec!["translate", "dictation"]);
}
