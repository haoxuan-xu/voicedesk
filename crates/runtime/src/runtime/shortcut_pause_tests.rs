use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use asr_cloud::CloudAsrConfig;
use asr_local::{ModelBackend, RecognitionTuning};
use audio::AudioConfig;
use dictation_api::{
    AudioSource, HotkeySource, KeyCaptureListener, ModelStore, ShortcutListener, TextInjector,
};
use dictation_types::{
    AppError, AppResult, CapturedKey, ErrorKind, HotkeyBinding, HotkeyNotice, HotkeyTriggerMode,
    InsertMethod, InsertOutcome, KeyCaptureEvent, KeyCaptureNotice, Language, Languages,
    ModelDescriptor, ModelId, ModelKind, ModifierKey, OutputTiming, PermissionKind, PlatformTarget,
    ProviderId, RecordingSource, ShortcutEvent, ShortcutId, ShortcutState, UserSettings,
};
use llm_cloud::CloudLlmConfig;
use llm_local::LlmLocalConfig;
use model_store::{LocalModelStore, ModelCatalog, ModelsConfig};
use pipeline::{PipelineConfig, PipelineEvent};

use super::llm_tests::fakes::{
    ASR_ENGINE_ID, DICTATE_SHORTCUT_ID, FixedAudio, PassThroughSplitter, RecordingInjector,
    StubBackend, TempDir,
};
use super::{DictationRuntime, DictationSetup, RuntimeEvent, TestOverrides};
use crate::{RuntimeConfig, RuntimeDeps};

const ASR_MODEL_ID: &str = "asr-shortcut-pause-test";

const EVENT_WAIT: Duration = Duration::from_secs(4);
const QUIET_WAIT: Duration = Duration::from_millis(250);
const SHORT_COMMAND_TIMEOUT_MS: u64 = 60;

fn event_wait() -> Duration {
    EVENT_WAIT
}

fn quiet_wait() -> Duration {
    QUIET_WAIT
}

struct TrackingHotkeys {
    bindings: Mutex<Vec<HotkeyBinding>>,
    listener: Mutex<Option<ShortcutListener>>,
    capture_listener: Mutex<Option<KeyCaptureListener>>,
    listening: AtomicBool,
    capturing: AtomicBool,
    fail_capture: AtomicBool,
    listen_calls: AtomicUsize,
    stop_calls: AtomicUsize,
    stop_capture_calls: AtomicUsize,
}

impl TrackingHotkeys {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            bindings: Mutex::new(Vec::new()),
            listener: Mutex::new(None),
            capture_listener: Mutex::new(None),
            listening: AtomicBool::new(false),
            capturing: AtomicBool::new(false),
            fail_capture: AtomicBool::new(false),
            listen_calls: AtomicUsize::new(0),
            stop_calls: AtomicUsize::new(0),
            stop_capture_calls: AtomicUsize::new(0),
        })
    }

    fn is_listening(&self) -> bool {
        self.listening.load(Ordering::SeqCst)
    }

    fn is_capturing(&self) -> bool {
        self.capturing.load(Ordering::SeqCst)
    }

    fn current_bindings(&self) -> Vec<HotkeyBinding> {
        self.bindings.lock().unwrap().clone()
    }

    fn press(&self, state: ShortcutState, timestamp_ms: u64) {
        if let Some(listener) = self.listener.lock().unwrap().as_mut() {
            listener(HotkeyNotice::Shortcut(ShortcutEvent {
                binding_id: ShortcutId::new(DICTATE_SHORTCUT_ID),
                state,
                timestamp_ms,
            }));
        }
    }

    fn emit_capture(&self, notice: KeyCaptureNotice) {
        if let Some(listener) = self.capture_listener.lock().unwrap().as_mut() {
            listener(notice);
        }
    }
}

impl HotkeySource for TrackingHotkeys {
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
        Ok(self.current_bindings())
    }

    fn listen(&self, listener: ShortcutListener) -> AppResult<()> {
        *self.listener.lock().unwrap() = Some(listener);
        self.listening.store(true, Ordering::SeqCst);
        self.listen_calls.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn stop_listening(&self) -> AppResult<()> {
        *self.listener.lock().unwrap() = None;
        self.listening.store(false, Ordering::SeqCst);
        self.stop_calls.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    fn start_key_capture(&self, listener: KeyCaptureListener) -> AppResult<()> {
        if self.fail_capture.load(Ordering::SeqCst) {
            return Err(AppError::permission_denied(
                Some(PermissionKind::Accessibility),
                "accessibility required",
            ));
        }
        *self.capture_listener.lock().unwrap() = Some(listener);
        self.capturing.store(true, Ordering::SeqCst);
        Ok(())
    }

    fn stop_key_capture(&self) -> AppResult<()> {
        *self.capture_listener.lock().unwrap() = None;
        self.capturing.store(false, Ordering::SeqCst);
        self.stop_capture_calls.fetch_add(1, Ordering::SeqCst);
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

fn setup_with_hotkey(binding: HotkeyBinding) -> DictationSetup {
    let mut settings = UserSettings::new(Languages::parse("en").unwrap());
    settings.asr_model_id = Some(ModelId::new(ASR_MODEL_ID));
    settings.recording_source = Some(RecordingSource::Microphone);
    settings.insert_method = Some(InsertMethod::SimulatedTyping);
    settings.output_timing = Some(OutputTiming::AtTheEnd);
    settings.hotkeys = vec![binding];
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

fn start_test_runtime(
    label: &str,
) -> (
    TempDir,
    DictationRuntime,
    Arc<TrackingHotkeys>,
    Arc<RecordingInjector>,
    Receiver<RuntimeEvent>,
) {
    let hotkeys = TrackingHotkeys::new();
    let injector = RecordingInjector::new();
    let (dir, runtime, rx) = start_runtime_with_parts(
        label,
        Arc::clone(&hotkeys) as Arc<dyn HotkeySource>,
        Arc::clone(&injector) as Arc<dyn TextInjector>,
        RuntimeConfig::bundled().unwrap(),
    );
    (dir, runtime, hotkeys, injector, rx)
}

fn wait_for_event(rx: &Receiver<RuntimeEvent>, predicate: impl Fn(&RuntimeEvent) -> bool) {
    let deadline = std::time::Instant::now() + event_wait();
    while std::time::Instant::now() < deadline {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        let event = rx.recv_timeout(left).expect("timed out waiting for event");
        if predicate(&event) {
            return;
        }
    }
    panic!("expected runtime event did not arrive");
}

#[test]
fn pause_stops_listening_suppresses_dictation_and_resume_restores_latest_bindings() {
    let (_dir, runtime, hotkeys, injector, rx) = start_test_runtime("runtime-pause-resume");
    let initial = HotkeyBinding::standalone_modifier(
        ShortcutId::new(DICTATE_SHORTCUT_ID),
        ModifierKey::RightControl,
        HotkeyTriggerMode::ToggleOnPress,
    );
    runtime.configure(setup_with_hotkey(initial));
    wait_for_event(&rx, |ev| matches!(ev, RuntimeEvent::ModelLoaded(_)));
    assert!(hotkeys.is_listening());

    runtime.pause_shortcuts().unwrap();
    assert!(!hotkeys.is_listening());
    runtime.pause_shortcuts().unwrap();
    assert_eq!(hotkeys.stop_calls.load(Ordering::SeqCst), 1);

    let mut now = 0u64;
    let mut next_ts = || {
        now += 1;
        now
    };
    hotkeys.press(ShortcutState::Pressed, next_ts());
    hotkeys.press(ShortcutState::Released, next_ts());
    assert!(
        rx.recv_timeout(quiet_wait()).is_err(),
        "paused shortcuts must not emit Listening or ShortcutsStopped"
    );

    let chord = HotkeyBinding::modifier_combination(
        ShortcutId::new(DICTATE_SHORTCUT_ID),
        vec![ModifierKey::LeftControl, ModifierKey::LeftMeta],
        HotkeyTriggerMode::ToggleOnPress,
    );
    let listens_before = hotkeys.listen_calls.load(Ordering::SeqCst);
    runtime.configure(setup_with_hotkey(chord.clone()));
    assert!(rx.recv_timeout(quiet_wait()).is_err());
    assert!(!hotkeys.is_listening());
    assert_eq!(hotkeys.listen_calls.load(Ordering::SeqCst), listens_before);

    runtime.resume_shortcuts().unwrap();
    assert!(hotkeys.is_listening());
    assert_eq!(hotkeys.current_bindings(), vec![chord]);
    let listens_after = hotkeys.listen_calls.load(Ordering::SeqCst);
    assert_eq!(listens_after, listens_before + 1);
    runtime.resume_shortcuts().unwrap();
    assert_eq!(hotkeys.listen_calls.load(Ordering::SeqCst), listens_after);

    hotkeys.press(ShortcutState::Pressed, next_ts());
    hotkeys.press(ShortcutState::Released, next_ts());
    wait_for_event(&rx, |ev| matches!(ev, RuntimeEvent::Listening(_)));
    hotkeys.press(ShortcutState::Pressed, next_ts());
    hotkeys.press(ShortcutState::Released, next_ts());
    wait_for_event(&rx, |ev| {
        matches!(ev, RuntimeEvent::Dictation(PipelineEvent::Completed { .. }))
    });
    assert_eq!(injector.take(), vec!["resumed ok".to_owned()]);
}

#[test]
fn pausing_during_active_recording_cancels_it_and_stops_watching() {
    let (_dir, runtime, hotkeys, _injector, rx) = start_test_runtime("runtime-pause-recording");
    let binding = HotkeyBinding::standalone_modifier(
        ShortcutId::new(DICTATE_SHORTCUT_ID),
        ModifierKey::RightControl,
        HotkeyTriggerMode::ToggleOnPress,
    );
    runtime.configure(setup_with_hotkey(binding));
    wait_for_event(&rx, |ev| matches!(ev, RuntimeEvent::ModelLoaded(_)));

    hotkeys.press(ShortcutState::Pressed, 0);
    hotkeys.press(ShortcutState::Released, 1);
    wait_for_event(&rx, |ev| matches!(ev, RuntimeEvent::Listening(_)));

    runtime.pause_shortcuts().unwrap();
    assert!(!hotkeys.is_listening());
    wait_for_event(&rx, |ev| {
        matches!(ev, RuntimeEvent::Dictation(PipelineEvent::Cancelled { .. }))
    });

    runtime.resume_shortcuts().unwrap();
    assert!(hotkeys.is_listening());
}

struct BlockingInjector {
    entered: Sender<()>,
    release: Mutex<Receiver<()>>,
    inserted: Mutex<Vec<String>>,
}

impl TextInjector for BlockingInjector {
    fn insert(&self, text: &str, method: InsertMethod) -> AppResult<InsertOutcome> {
        let _ = self.entered.send(());
        let _ = self.release.lock().unwrap().recv();
        self.inserted.lock().unwrap().push(text.to_owned());
        Ok(InsertOutcome::success(method))
    }
}

fn start_runtime_with_parts(
    label: &str,
    hotkeys: Arc<dyn HotkeySource>,
    injector: Arc<dyn TextInjector>,
    config: RuntimeConfig,
) -> (TempDir, DictationRuntime, Receiver<RuntimeEvent>) {
    let dir = TempDir::new(label);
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
    let (tx, rx) = channel();
    let runtime = DictationRuntime::start_with_overrides(
        RuntimeDeps {
            audio: Arc::new(FixedAudio) as Arc<dyn AudioSource>,
            system_audio: None,
            injector,
            hotkeys,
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
                text: "resumed ok".to_owned(),
                loads: Arc::new(AtomicUsize::new(0)),
            }) as Arc<dyn ModelBackend>]),
            splitter: Some(Arc::new(PassThroughSplitter)),
            ..TestOverrides::default()
        },
        Arc::new(move |event| {
            let _ = tx.send(event.clone());
        }),
    );
    (dir, runtime, rx)
}

#[test]
fn pausing_and_resuming_during_processing_does_not_wait_for_worker_or_deadlock() {
    let (entered_tx, entered_rx) = channel();
    let (release_tx, release_rx) = channel();
    let injector = Arc::new(BlockingInjector {
        entered: entered_tx,
        release: Mutex::new(release_rx),
        inserted: Mutex::new(Vec::new()),
    });
    let hotkeys = TrackingHotkeys::new();
    let (_dir, runtime, rx) = start_runtime_with_parts(
        "runtime-pause-during-processing",
        Arc::clone(&hotkeys) as Arc<dyn HotkeySource>,
        Arc::clone(&injector) as Arc<dyn TextInjector>,
        RuntimeConfig::bundled().unwrap(),
    );
    let runtime = Arc::new(runtime);

    let initial = HotkeyBinding::standalone_modifier(
        ShortcutId::new(DICTATE_SHORTCUT_ID),
        ModifierKey::RightControl,
        HotkeyTriggerMode::ToggleOnPress,
    );
    runtime.configure(setup_with_hotkey(initial));
    wait_for_event(&rx, |ev| matches!(ev, RuntimeEvent::ModelLoaded(_)));

    hotkeys.press(ShortcutState::Pressed, 0);
    hotkeys.press(ShortcutState::Released, 1);
    wait_for_event(&rx, |ev| matches!(ev, RuntimeEvent::Listening(_)));
    hotkeys.press(ShortcutState::Pressed, 2);
    hotkeys.press(ShortcutState::Released, 3);
    entered_rx
        .recv_timeout(event_wait())
        .expect("worker must enter injector.insert");

    let updated = HotkeyBinding::standalone_modifier(
        ShortcutId::new(DICTATE_SHORTCUT_ID),
        ModifierKey::RightAlt,
        HotkeyTriggerMode::ToggleOnPress,
    );
    let (done_tx, done_rx) = channel();
    let runtime_for_pause = Arc::clone(&runtime);
    let hotkeys_for_pause = Arc::clone(&hotkeys);
    let updated_for_pause = updated.clone();
    std::thread::spawn(move || {
        runtime_for_pause.pause_shortcuts().unwrap();
        assert!(!hotkeys_for_pause.is_listening());
        runtime_for_pause.configure(setup_with_hotkey(updated_for_pause));
        runtime_for_pause.resume_shortcuts().unwrap();
        assert!(hotkeys_for_pause.is_listening());
        let _ = done_tx.send(());
    });

    let completed_before_insert = done_rx.recv_timeout(Duration::from_secs(1)).is_ok();
    let _ = release_tx.send(());
    assert!(
        completed_before_insert,
        "pause_shortcuts and resume_shortcuts must not wait for the processing dictation worker"
    );
    assert_eq!(hotkeys.current_bindings(), vec![updated]);

    wait_for_event(&rx, |ev| {
        matches!(ev, RuntimeEvent::Dictation(PipelineEvent::Completed { .. }))
    });
    assert_eq!(
        *injector.inserted.lock().unwrap(),
        vec!["resumed ok".to_owned()]
    );
}

struct StallingStopHotkeys {
    inner: Arc<TrackingHotkeys>,
    release_stop: Mutex<Receiver<()>>,
}

impl HotkeySource for StallingStopHotkeys {
    fn register(&self, binding: HotkeyBinding) -> AppResult<()> {
        self.inner.register(binding)
    }

    fn unregister(&self, id: &ShortcutId) -> AppResult<bool> {
        self.inner.unregister(id)
    }

    fn clear(&self) -> AppResult<()> {
        self.inner.clear()
    }

    fn list_bindings(&self) -> AppResult<Vec<HotkeyBinding>> {
        self.inner.list_bindings()
    }

    fn listen(&self, listener: ShortcutListener) -> AppResult<()> {
        self.inner.listen(listener)
    }

    fn stop_listening(&self) -> AppResult<()> {
        let _ = self.release_stop.lock().unwrap().recv();
        self.inner.stop_listening()
    }
}

#[test]
fn pause_shortcuts_times_out_when_hotkey_source_stalls() {
    let (release_tx, release_rx) = channel();
    let hotkeys = Arc::new(StallingStopHotkeys {
        inner: TrackingHotkeys::new(),
        release_stop: Mutex::new(release_rx),
    });
    let mut config = RuntimeConfig::bundled().unwrap();
    config.shortcut_command_timeout_ms = SHORT_COMMAND_TIMEOUT_MS;
    let (_dir, runtime, rx) = start_runtime_with_parts(
        "runtime-pause-timeout",
        Arc::clone(&hotkeys) as Arc<dyn HotkeySource>,
        RecordingInjector::new() as Arc<dyn TextInjector>,
        config,
    );
    let runtime = Arc::new(runtime);
    let binding = HotkeyBinding::standalone_modifier(
        ShortcutId::new(DICTATE_SHORTCUT_ID),
        ModifierKey::RightControl,
        HotkeyTriggerMode::ToggleOnPress,
    );
    runtime.configure(setup_with_hotkey(binding));
    wait_for_event(&rx, |ev| matches!(ev, RuntimeEvent::ModelLoaded(_)));

    let (result_tx, result_rx) = channel();
    let runtime_for_call = Arc::clone(&runtime);
    std::thread::spawn(move || {
        let _ = result_tx.send(runtime_for_call.pause_shortcuts());
    });

    let outcome = result_rx.recv_timeout(Duration::from_secs(1));
    let _ = release_tx.send(());
    let err = outcome
        .expect("pause_shortcuts must time out rather than block indefinitely")
        .expect_err("stalled hotkey source must return a timeout error");
    assert_eq!(err.kind, ErrorKind::Timeout);
}

#[test]
fn key_capture_pauses_global_shortcuts_forwards_events_and_restores_latest_bindings() {
    let (_dir, runtime, hotkeys, _injector, rx) = start_test_runtime("runtime-key-capture");
    let initial = HotkeyBinding::standalone_modifier(
        ShortcutId::new(DICTATE_SHORTCUT_ID),
        ModifierKey::RightAlt,
        HotkeyTriggerMode::ToggleOnPress,
    );
    runtime.configure(setup_with_hotkey(initial));
    wait_for_event(&rx, |ev| matches!(ev, RuntimeEvent::ModelLoaded(_)));
    assert!(hotkeys.is_listening());
    assert!(!hotkeys.is_capturing());

    let (cap_tx, cap_rx) = channel();
    runtime
        .start_key_capture(Box::new(move |notice| {
            let _ = cap_tx.send(notice);
        }))
        .unwrap();
    assert!(!hotkeys.is_listening());
    assert!(hotkeys.is_capturing());

    let fn_down = KeyCaptureNotice::Key(KeyCaptureEvent {
        key: CapturedKey::Modifier(ModifierKey::Fn),
        pressed: true,
        held_modifiers: vec![ModifierKey::Fn],
        repeat: false,
    });
    hotkeys.emit_capture(fn_down.clone());
    assert_eq!(cap_rx.recv_timeout(event_wait()).unwrap(), fn_down);

    let updated = HotkeyBinding::standalone_modifier(
        ShortcutId::new(DICTATE_SHORTCUT_ID),
        ModifierKey::Fn,
        HotkeyTriggerMode::HoldToTalk,
    );
    runtime.configure(setup_with_hotkey(updated.clone()));
    assert!(!hotkeys.is_listening());
    assert!(hotkeys.is_capturing());

    runtime.stop_key_capture().unwrap();
    assert!(!hotkeys.is_capturing());
    assert!(hotkeys.is_listening());
    assert_eq!(hotkeys.current_bindings(), vec![updated]);

    hotkeys.fail_capture.store(true, Ordering::SeqCst);
    let err = runtime
        .start_key_capture(Box::new(|_| {}))
        .expect_err("permission failure must propagate");
    assert_eq!(
        err.kind,
        ErrorKind::PermissionDenied(Some(PermissionKind::Accessibility))
    );
    assert!(!hotkeys.is_listening());
    assert!(!hotkeys.is_capturing());

    runtime.stop_key_capture().unwrap();
    assert!(hotkeys.is_listening());

    hotkeys.fail_capture.store(false, Ordering::SeqCst);
    runtime.start_key_capture(Box::new(|_| {})).unwrap();
    assert!(hotkeys.is_capturing());
    runtime.resume_shortcuts().unwrap();
    assert!(!hotkeys.is_capturing());
    assert!(hotkeys.is_listening());
}
