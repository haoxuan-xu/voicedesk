use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use asr_cloud::CloudAsrConfig;
use asr_local::{ModelBackend, RecognitionTuning};
use audio::AudioConfig;
use dictation_api::{
    AudioSource, HotkeySource, KeyCaptureListener, ModelStore, ShortcutListener, TextInjector,
};
use dictation_types::{
    AppResult, HotkeyBinding, HotkeyTriggerMode, InsertMethod, Language, Languages, LlmCapability,
    Mode, ModeId, ModeOutput, ModelDescriptor, ModelId, ModelKind, ModifierKey, OutputTiming,
    PlatformTarget, ProviderId, RecordingSource, ShortcutId, UserSettings,
};
use llm_cloud::CloudLlmConfig;
use llm_local::LlmLocalConfig;
use model_store::{LocalModelStore, ModelCatalog, ModelsConfig};
use pipeline::{PipelineConfig, PipelineEvent};

use super::llm_tests::fakes::{
    ASR_ENGINE_ID, DICTATE_SHORTCUT_ID, FixedAudio, PassThroughSplitter, RecordingInjector,
    StubBackend, TempDir,
};
use super::{DictationRuntime, DictationSetup, ModeSetup, RuntimeEvent, TestOverrides};
use crate::{RuntimeConfig, RuntimeDeps};

const ASR_MODEL_ID: &str = "asr-tray-trigger-test";
const EVENT_WAIT: Duration = Duration::from_secs(4);
const QUIET_WAIT: Duration = Duration::from_millis(200);

struct SimpleHotkeys {
    bindings: Mutex<Vec<HotkeyBinding>>,
    listener: Mutex<Option<ShortcutListener>>,
    capture_listener: Mutex<Option<KeyCaptureListener>>,
    listening: AtomicBool,
    capturing: AtomicBool,
}

impl SimpleHotkeys {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            bindings: Mutex::new(Vec::new()),
            listener: Mutex::new(None),
            capture_listener: Mutex::new(None),
            listening: AtomicBool::new(false),
            capturing: AtomicBool::new(false),
        })
    }

    fn is_listening(&self) -> bool {
        self.listening.load(Ordering::SeqCst)
    }

    fn is_capturing(&self) -> bool {
        self.capturing.load(Ordering::SeqCst)
    }
}

impl HotkeySource for SimpleHotkeys {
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
        *self.listener.lock().unwrap() = Some(listener);
        self.listening.store(true, Ordering::SeqCst);
        Ok(())
    }

    fn stop_listening(&self) -> AppResult<()> {
        *self.listener.lock().unwrap() = None;
        self.listening.store(false, Ordering::SeqCst);
        Ok(())
    }

    fn start_key_capture(&self, listener: KeyCaptureListener) -> AppResult<()> {
        *self.capture_listener.lock().unwrap() = Some(listener);
        self.capturing.store(true, Ordering::SeqCst);
        Ok(())
    }

    fn stop_key_capture(&self) -> AppResult<()> {
        *self.capture_listener.lock().unwrap() = None;
        self.capturing.store(false, Ordering::SeqCst);
        Ok(())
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
    ModelCatalog::new(vec![asr]).unwrap()
}

fn start_test_runtime(
    label: &str,
) -> (
    TempDir,
    DictationRuntime,
    Arc<SimpleHotkeys>,
    Arc<RecordingInjector>,
    Receiver<RuntimeEvent>,
) {
    let dir = TempDir::new(label);
    let catalog = test_catalog();
    let models_config = ModelsConfig::bundled().unwrap();
    let models = Arc::new(
        LocalModelStore::new(
            catalog.clone(),
            dir.0.join("models"),
            &models_config.download,
            Vec::new(),
        )
        .unwrap(),
    );
    let audio = Arc::new(FixedAudio);
    let hotkeys = SimpleHotkeys::new();
    let injector = RecordingInjector::new();
    let (tx, rx) = channel();
    let mut overrides = TestOverrides::default();
    let backend: Arc<dyn ModelBackend> = Arc::new(StubBackend {
        text: "hello from tray".to_owned(),
        loads: Arc::new(AtomicUsize::new(0)),
    });
    overrides.backends = Some(vec![backend]);
    overrides.splitter = Some(Arc::new(PassThroughSplitter));
    let runtime = DictationRuntime::start_with_overrides(
        RuntimeDeps {
            audio: audio as Arc<dyn AudioSource>,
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
            config: RuntimeConfig::bundled().unwrap(),
            history: None,
            recordings_dir: None,
            learning: None,
            audio_muter: None,
            sound_cues: None,
        },
        overrides,
        Arc::new(move |event| {
            let _ = tx.send(event.clone());
        }),
    );
    (dir, runtime, hotkeys, injector, rx)
}

fn setup_with_modes() -> DictationSetup {
    let mut settings = UserSettings::new(Languages::parse("en").unwrap());
    settings.asr_model_id = Some(ModelId::new(ASR_MODEL_ID));
    settings.recording_source = Some(RecordingSource::Microphone);
    settings.insert_method = Some(InsertMethod::SimulatedTyping);
    settings.output_timing = Some(OutputTiming::AtTheEnd);
    settings.hotkeys = vec![HotkeyBinding::standalone_modifier(
        ShortcutId::new(DICTATE_SHORTCUT_ID),
        ModifierKey::RightControl,
        HotkeyTriggerMode::ToggleOnPress,
    )];
    let ask_mode = Mode::with_llm(ModeId::new("ask"), "Ask", "Answer the question.")
        .with_output(ModeOutput::DisplayOnly);
    DictationSetup {
        settings,
        fillers: None,
        terms: Vec::new(),
        correction_prompt: None,
        correction_dictionary_template: None,
        modes: vec![ModeSetup {
            mode: ask_mode,
            dictionary_template: None,
            llm_model_id: None,
            required_capability: Some(LlmCapability::Ask),
        }],
        cloud_asrs: Vec::new(),
        custom_llms: Vec::new(),
        learning_enabled: false,
    }
}

fn wait_for_event<T>(
    rx: &Receiver<RuntimeEvent>,
    mut map: impl FnMut(RuntimeEvent) -> Option<T>,
) -> T {
    let deadline = std::time::Instant::now() + EVENT_WAIT;
    while std::time::Instant::now() < deadline {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        let event = rx.recv_timeout(left).expect("timed out waiting for event");
        if let Some(found) = map(event) {
            return found;
        }
    }
    panic!("expected runtime event did not arrive");
}

#[test]
fn trigger_start_and_stop_dictate_even_while_global_shortcuts_are_paused() {
    let (_dir, runtime, hotkeys, injector, rx) = start_test_runtime("runtime-tray-trigger");
    runtime.configure(setup_with_modes());
    wait_for_event(&rx, |ev| {
        matches!(ev, RuntimeEvent::ModelLoaded(_)).then_some(())
    });
    assert!(hotkeys.is_listening());

    runtime.pause_shortcuts().unwrap();
    assert!(!hotkeys.is_listening());

    runtime.trigger_start(ShortcutId::new(DICTATE_SHORTCUT_ID), None);
    wait_for_event(&rx, |ev| {
        matches!(ev, RuntimeEvent::Listening(_)).then_some(())
    });

    runtime.trigger_start(ShortcutId::new(DICTATE_SHORTCUT_ID), None);

    runtime.trigger_stop();
    wait_for_event(&rx, |ev| {
        matches!(ev, RuntimeEvent::Dictation(PipelineEvent::Completed { .. })).then_some(())
    });
    assert_eq!(injector.take(), vec!["hello from tray".to_owned()]);
    assert!(!hotkeys.is_listening());
}

#[test]
fn trigger_start_checks_mode_readiness_for_ask_mode() {
    let (_dir, runtime, _hotkeys, _injector, rx) = start_test_runtime("runtime-tray-mode-check");
    runtime.configure(setup_with_modes());
    wait_for_event(&rx, |ev| {
        matches!(ev, RuntimeEvent::ModelLoaded(_)).then_some(())
    });

    runtime.trigger_start(ShortcutId::new("ask"), Some(ModeId::new("ask")));
    let mode = wait_for_event(&rx, |ev| match ev {
        RuntimeEvent::ModeNotReady { mode, .. } => Some(mode),
        _ => None,
    });
    assert_eq!(mode.as_str(), "ask");
}

#[test]
fn stop_key_capture_only_ends_capture_without_resuming_user_paused_shortcuts() {
    let (_dir, runtime, hotkeys, _injector, rx) = start_test_runtime("runtime-stop-capture-only");
    runtime.configure(setup_with_modes());
    wait_for_event(&rx, |ev| {
        matches!(ev, RuntimeEvent::ModelLoaded(_)).then_some(())
    });
    assert!(hotkeys.is_listening());

    runtime.pause_shortcuts().unwrap();
    assert!(!hotkeys.is_listening());

    runtime.start_key_capture(Box::new(|_| {})).unwrap();
    assert!(hotkeys.is_capturing());
    assert!(!hotkeys.is_listening());

    runtime.stop_key_capture_only().unwrap();
    assert!(!hotkeys.is_capturing());
    assert!(!hotkeys.is_listening());
    assert!(rx.recv_timeout(QUIET_WAIT).is_err());

    runtime.resume_shortcuts().unwrap();
    assert!(hotkeys.is_listening());
}
