use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use asr_cloud::CloudAsrConfig;
use asr_local::{ModelBackend, RecognitionTuning};
use audio::AudioConfig;
use dictation_api::{AudioSource, HotkeySource, ModelStore, ShortcutListener, TextInjector};
use dictation_types::{
    AppError, AppResult, ErrorKind, HotkeyBinding, HotkeyNotice, HotkeyTriggerMode, InsertMethod,
    KeyCode, Language, Languages, ModelDescriptor, ModelId, ModelKind, ModifierKey, OutputTiming,
    PlatformTarget, ProviderId, RecordingSource, ShortcutEvent, ShortcutId, ShortcutState,
    UserSettings,
};
use llm_cloud::CloudLlmConfig;
use llm_local::LlmLocalConfig;
use model_store::{LocalModelStore, ModelCatalog, ModelsConfig};
use pipeline::{PipelineConfig, PipelineEvent};

use super::llm_tests::fakes::{
    ASR_ENGINE_ID, DICTATE_SHORTCUT_ID, FixedAudio, PassThroughSplitter, RecordingInjector,
    StubBackend, TempDir,
};
use super::{CANCEL_SHORTCUT, DictationRuntime, DictationSetup, RuntimeEvent, TestOverrides};
use crate::{RuntimeConfig, RuntimeDeps, ShortcutRecoveryConfig};

const ASR_MODEL_ID: &str = "asr-shortcut-conflict-test";
const TRANSLATE_SHORTCUT_ID: &str = "translate";

/// Models X11 passive grab conflict behavior: before listening starts, `register` accepts bindings
/// and `listen` drops only conflicting bindings while keeping the listener active for the rest;
/// while already listening, `register` immediately rejects conflicting bindings without keeping
/// them.
struct ConflictHotkeys {
    conflicting: Mutex<BTreeSet<ShortcutId>>,
    bindings: Mutex<Vec<HotkeyBinding>>,
    listener: Mutex<Option<ShortcutListener>>,
    listening: AtomicBool,
    listen_calls: AtomicUsize,
    registered_tx: Sender<ShortcutId>,
    listen_tx: Sender<usize>,
}

impl ConflictHotkeys {
    fn new(
        conflicting: impl IntoIterator<Item = ShortcutId>,
    ) -> (Arc<Self>, Receiver<ShortcutId>, Receiver<usize>) {
        let (registered_tx, registered_rx) = channel();
        let (listen_tx, listen_rx) = channel();
        let hotkeys = Arc::new(Self {
            conflicting: Mutex::new(conflicting.into_iter().collect()),
            bindings: Mutex::new(Vec::new()),
            listener: Mutex::new(None),
            listening: AtomicBool::new(false),
            listen_calls: AtomicUsize::new(0),
            registered_tx,
            listen_tx,
        });
        (hotkeys, registered_rx, listen_rx)
    }

    fn tap(&self, id: &str, ts: &mut u64) {
        let is_bound = self
            .bindings
            .lock()
            .unwrap()
            .iter()
            .any(|b| b.id.as_str() == id);
        if !self.listening.load(Ordering::SeqCst) || !is_bound {
            return;
        }
        for state in [ShortcutState::Pressed, ShortcutState::Released] {
            let at = *ts;
            *ts += 1;
            if let Some(listener) = self.listener.lock().unwrap().as_mut() {
                listener(HotkeyNotice::Shortcut(ShortcutEvent {
                    binding_id: ShortcutId::new(id),
                    state,
                    timestamp_ms: at,
                }));
            }
        }
    }

    fn simulate_watching_stopped(&self) {
        self.listening.store(false, Ordering::SeqCst);
        if let Some(listener) = self.listener.lock().unwrap().as_mut() {
            listener(HotkeyNotice::WatchingStopped);
        }
    }
}

impl HotkeySource for ConflictHotkeys {
    fn register(&self, binding: HotkeyBinding) -> AppResult<()> {
        if self.listening.load(Ordering::SeqCst)
            && self.conflicting.lock().unwrap().contains(&binding.id)
        {
            return Err(AppError::hotkey(format!(
                "shortcut '{}' grab is already held by another application",
                binding.id
            )));
        }
        let id = binding.id.clone();
        let mut bindings = self.bindings.lock().unwrap();
        bindings.retain(|existing| existing.id != binding.id);
        bindings.push(binding);
        let _ = self.registered_tx.send(id);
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
        let _ = self.listen_tx.send(attempt);
        let starting = !self.listening.load(Ordering::SeqCst);
        *self.listener.lock().unwrap() = Some(listener);
        self.listening.store(true, Ordering::SeqCst);
        if starting {
            let conflicting = self.conflicting.lock().unwrap();
            let mut bindings = self.bindings.lock().unwrap();
            let mut rejected = None;
            bindings.retain(|binding| {
                if conflicting.contains(&binding.id) {
                    if rejected.is_none() {
                        rejected = Some(binding.id.clone());
                    }
                    false
                } else {
                    true
                }
            });
            if let Some(id) = rejected {
                return Err(AppError::hotkey(format!(
                    "shortcut '{id}' grab is already held by another application"
                )));
            }
        }
        Ok(())
    }

    fn stop_listening(&self) -> AppResult<()> {
        *self.listener.lock().unwrap() = None;
        self.listening.store(false, Ordering::SeqCst);
        Ok(())
    }
}

fn setup_with(hotkeys: Vec<HotkeyBinding>) -> DictationSetup {
    let mut settings = UserSettings::new(Languages::parse("en").unwrap());
    settings.asr_model_id = Some(ModelId::new(ASR_MODEL_ID));
    settings.recording_source = Some(RecordingSource::Microphone);
    settings.insert_method = Some(InsertMethod::SimulatedTyping);
    settings.output_timing = Some(OutputTiming::AtTheEnd);
    settings.hotkeys = hotkeys;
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

fn start_runtime(
    label: &str,
    hotkeys: Arc<ConflictHotkeys>,
) -> (
    TempDir,
    DictationRuntime,
    Arc<RecordingInjector>,
    Receiver<RuntimeEvent>,
) {
    let dir = TempDir::new(label);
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
    let catalog = ModelCatalog::new(vec![asr]).unwrap();
    let models = Arc::new(
        LocalModelStore::new(
            catalog.clone(),
            dir.0.join("models"),
            &ModelsConfig::bundled().unwrap().download,
            Vec::new(),
        )
        .unwrap(),
    );
    let injector = RecordingInjector::new();
    let mut config = RuntimeConfig::bundled().unwrap();
    config.shortcut_recovery = ShortcutRecoveryConfig {
        initial_delay_ms: 1,
        max_delay_ms: 2,
    };
    let (tx, rx) = channel();
    let runtime = DictationRuntime::start_with_overrides(
        RuntimeDeps {
            audio: Arc::new(FixedAudio) as Arc<dyn AudioSource>,
            system_audio: None,
            injector: Arc::clone(&injector) as Arc<dyn TextInjector>,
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
            history: None,
            recordings_dir: None,
            learning: None,
            audio_muter: None,
            sound_cues: None,
        },
        TestOverrides {
            backends: Some(vec![Arc::new(StubBackend {
                text: "dictation works".to_owned(),
                loads: Arc::new(AtomicUsize::new(0)),
            }) as Arc<dyn ModelBackend>]),
            splitter: Some(Arc::new(PassThroughSplitter)),
            ..TestOverrides::default()
        },
        Arc::new(move |event| drop(tx.send(event.clone()))),
    );
    (dir, runtime, injector, rx)
}

fn wait_for(rx: &Receiver<RuntimeEvent>, predicate: impl Fn(&RuntimeEvent) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        let left = deadline.saturating_duration_since(Instant::now());
        if predicate(&rx.recv_timeout(left).expect("timed out waiting for event")) {
            return;
        }
    }
    panic!("expected runtime event did not arrive");
}

fn wait_for_registered(rx: &Receiver<ShortcutId>, wanted: &str) {
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        let left = deadline.saturating_duration_since(Instant::now());
        if rx
            .recv_timeout(left)
            .expect("timed out waiting for shortcut registration")
            .as_str()
            == wanted
        {
            return;
        }
    }
    panic!("expected shortcut '{wanted}' to be registered");
}

#[test]
fn startup_rebind_and_recovery_keep_non_conflicting_dictation_shortcut_working() {
    let (hotkeys, registered_rx, listen_rx) =
        ConflictHotkeys::new([ShortcutId::new(TRANSLATE_SHORTCUT_ID)]);
    let (_dir, runtime, injector, rx) =
        start_runtime("runtime-shortcut-partial-conflict", Arc::clone(&hotkeys));

    let dictate = HotkeyBinding::standalone_modifier(
        ShortcutId::new(DICTATE_SHORTCUT_ID),
        ModifierKey::RightControl,
        HotkeyTriggerMode::ToggleOnPress,
    );
    let translate = HotkeyBinding::combination(
        ShortcutId::new(TRANSLATE_SHORTCUT_ID),
        vec![ModifierKey::LeftControl, ModifierKey::LeftAlt],
        KeyCode::Space,
        HotkeyTriggerMode::ToggleOnPress,
    );

    runtime.configure(setup_with(vec![dictate.clone(), translate.clone()]));
    wait_for(
        &rx,
        |ev| matches!(ev, RuntimeEvent::Failed(err) if err.kind == ErrorKind::Hotkey),
    );
    wait_for(&rx, |ev| matches!(ev, RuntimeEvent::ModelLoaded(_)));
    assert_eq!(hotkeys.list_bindings().unwrap(), vec![dictate.clone()]);

    let mut ts = 0u64;
    hotkeys.tap(DICTATE_SHORTCUT_ID, &mut ts);
    wait_for(&rx, |ev| matches!(ev, RuntimeEvent::Listening(_)));
    wait_for_registered(&registered_rx, CANCEL_SHORTCUT);
    hotkeys.tap(DICTATE_SHORTCUT_ID, &mut ts);
    wait_for(&rx, |ev| {
        matches!(ev, RuntimeEvent::Dictation(PipelineEvent::Completed { .. }))
    });
    assert_eq!(injector.take(), vec!["dictation works".to_owned()]);

    let updated_dictate = HotkeyBinding::standalone_modifier(
        ShortcutId::new(DICTATE_SHORTCUT_ID),
        ModifierKey::RightAlt,
        HotkeyTriggerMode::ToggleOnPress,
    );
    runtime.configure(setup_with(vec![translate.clone(), updated_dictate.clone()]));
    wait_for(
        &rx,
        |ev| matches!(ev, RuntimeEvent::Failed(err) if err.kind == ErrorKind::Hotkey),
    );
    assert_eq!(
        hotkeys.list_bindings().unwrap(),
        vec![updated_dictate.clone()]
    );

    hotkeys.tap(DICTATE_SHORTCUT_ID, &mut ts);
    wait_for(&rx, |ev| matches!(ev, RuntimeEvent::Listening(_)));
    hotkeys.tap(DICTATE_SHORTCUT_ID, &mut ts);
    wait_for(&rx, |ev| {
        matches!(ev, RuntimeEvent::Dictation(PipelineEvent::Completed { .. }))
    });
    assert_eq!(injector.take(), vec![" dictation works".to_owned()]);

    while listen_rx.try_recv().is_ok() {}
    let calls_before = hotkeys.listen_calls.load(Ordering::SeqCst);
    hotkeys.simulate_watching_stopped();
    wait_for(
        &rx,
        |ev| matches!(ev, RuntimeEvent::Failed(err) if err.kind == ErrorKind::Hotkey),
    );
    assert_eq!(
        listen_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("recovery attempt must run"),
        calls_before + 1
    );
    assert!(
        listen_rx.recv_timeout(Duration::from_secs(1)).is_err(),
        "partial recovery must not re-enter endless backoff retries"
    );
    assert_eq!(hotkeys.list_bindings().unwrap(), vec![updated_dictate]);
}

#[test]
fn runtime_registers_macos_fn_fn_shift_and_fn_space_without_conflict() {
    let (hotkeys, registered_rx, listen_rx) = ConflictHotkeys::new([]);
    let (_dir, runtime, injector, rx) =
        start_runtime("runtime-macos-three-shortcuts", Arc::clone(&hotkeys));

    let dictate = HotkeyBinding::standalone_modifier(
        ShortcutId::new(DICTATE_SHORTCUT_ID),
        ModifierKey::Fn,
        HotkeyTriggerMode::ToggleOnPress,
    );
    let translate = HotkeyBinding::modifier_combination(
        ShortcutId::new(TRANSLATE_SHORTCUT_ID),
        vec![ModifierKey::Fn, ModifierKey::LeftShift],
        HotkeyTriggerMode::ToggleOnPress,
    );
    let ask = HotkeyBinding::combination(
        ShortcutId::new("ask"),
        vec![ModifierKey::Fn],
        KeyCode::Space,
        HotkeyTriggerMode::ToggleOnPress,
    );
    let expected = vec![dictate, translate, ask];

    runtime.configure(setup_with(expected.clone()));
    wait_for(&rx, |ev| matches!(ev, RuntimeEvent::ModelLoaded(_)));
    listen_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("runtime must start listening");
    assert_eq!(hotkeys.list_bindings().unwrap(), expected);

    let mut ts = 0u64;
    hotkeys.tap(DICTATE_SHORTCUT_ID, &mut ts);
    wait_for(&rx, |ev| matches!(ev, RuntimeEvent::Listening(_)));
    wait_for_registered(&registered_rx, CANCEL_SHORTCUT);
    hotkeys.tap(DICTATE_SHORTCUT_ID, &mut ts);
    wait_for(&rx, |ev| {
        matches!(ev, RuntimeEvent::Dictation(PipelineEvent::Completed { .. }))
    });
    assert_eq!(injector.take(), vec!["dictation works".to_owned()]);
    while let Ok(ev) = rx.try_recv() {
        assert!(
            !matches!(ev, RuntimeEvent::Failed(_)),
            "registering three non-conflicting shortcuts must not report failure: {ev:?}"
        );
    }
}
