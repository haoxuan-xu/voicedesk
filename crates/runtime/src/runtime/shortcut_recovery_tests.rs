use std::collections::{BTreeMap, VecDeque};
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
    Language, Languages, ModelDescriptor, ModelId, ModelKind, ModifierKey, OutputTiming,
    PermissionKind, PlatformTarget, ProviderId, RecordingSource, ShortcutEvent, ShortcutId,
    ShortcutState, UserSettings,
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
use crate::{RuntimeConfig, RuntimeDeps, ShortcutRecoveryConfig};

const ASR_MODEL_ID: &str = "asr-shortcut-recovery-test";

const EVENT_WAIT: Duration = Duration::from_secs(4);
const QUIET_WAIT: Duration = Duration::from_millis(250);
const FAST_INITIAL_DELAY_MS: u64 = 30;
const FAST_MAX_DELAY_MS: u64 = 60;
const PAUSE_CANCEL_DELAY_MS: u64 = 500;

fn event_wait() -> Duration {
    EVENT_WAIT
}

fn quiet_wait() -> Duration {
    QUIET_WAIT
}

fn fast_recovery_config() -> RuntimeConfig {
    let mut config = RuntimeConfig::bundled().unwrap();
    config.shortcut_recovery = ShortcutRecoveryConfig {
        initial_delay_ms: FAST_INITIAL_DELAY_MS,
        max_delay_ms: FAST_MAX_DELAY_MS,
    };
    config
}

struct RecoverableHotkeys {
    bindings: Mutex<Vec<HotkeyBinding>>,
    listener: Mutex<Option<ShortcutListener>>,
    listening: AtomicBool,
    listen_calls: AtomicUsize,
    listen_outcomes: Mutex<VecDeque<AppResult<()>>>,
    listen_timestamps: Mutex<Vec<Instant>>,
    listen_notified: Sender<usize>,
}

impl RecoverableHotkeys {
    fn new() -> (Arc<Self>, Receiver<usize>) {
        let (tx, rx) = channel();
        let hotkeys = Arc::new(Self {
            bindings: Mutex::new(Vec::new()),
            listener: Mutex::new(None),
            listening: AtomicBool::new(false),
            listen_calls: AtomicUsize::new(0),
            listen_outcomes: Mutex::new(VecDeque::new()),
            listen_timestamps: Mutex::new(Vec::new()),
            listen_notified: tx,
        });
        (hotkeys, rx)
    }

    fn queue_listen_outcomes(&self, outcomes: impl IntoIterator<Item = AppResult<()>>) {
        self.listen_outcomes.lock().unwrap().extend(outcomes);
    }

    fn is_listening(&self) -> bool {
        self.listening.load(Ordering::SeqCst)
    }

    fn listen_calls(&self) -> usize {
        self.listen_calls.load(Ordering::SeqCst)
    }

    fn listen_timestamps(&self) -> Vec<Instant> {
        self.listen_timestamps.lock().unwrap().clone()
    }

    fn simulate_watching_stopped(&self) {
        self.listening.store(false, Ordering::SeqCst);
        if let Some(listener) = self.listener.lock().unwrap().as_mut() {
            listener(HotkeyNotice::WatchingStopped);
        }
    }

    fn press(&self, state: ShortcutState, timestamp_ms: u64) {
        if !self.is_listening() {
            return;
        }
        if let Some(listener) = self.listener.lock().unwrap().as_mut() {
            listener(HotkeyNotice::Shortcut(ShortcutEvent {
                binding_id: ShortcutId::new(DICTATE_SHORTCUT_ID),
                state,
                timestamp_ms,
            }));
        }
    }
}

impl HotkeySource for RecoverableHotkeys {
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
        self.listen_timestamps.lock().unwrap().push(Instant::now());
        let outcome = self
            .listen_outcomes
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Ok(()));
        match outcome {
            Ok(()) => {
                *self.listener.lock().unwrap() = Some(listener);
                self.listening.store(true, Ordering::SeqCst);
                let _ = self.listen_notified.send(attempt);
                Ok(())
            }
            Err(err) => {
                *self.listener.lock().unwrap() = None;
                self.listening.store(false, Ordering::SeqCst);
                let _ = self.listen_notified.send(attempt);
                Err(err)
            }
        }
    }

    fn stop_listening(&self) -> AppResult<()> {
        *self.listener.lock().unwrap() = None;
        self.listening.store(false, Ordering::SeqCst);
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

fn start_recovery_runtime(
    label: &str,
    config: RuntimeConfig,
) -> (
    TempDir,
    DictationRuntime,
    Arc<RecoverableHotkeys>,
    Receiver<usize>,
    Arc<RecordingInjector>,
    Receiver<RuntimeEvent>,
) {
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
    let (hotkeys, listen_rx) = RecoverableHotkeys::new();
    let injector = RecordingInjector::new();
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
                text: "recovered ok".to_owned(),
                loads: Arc::new(AtomicUsize::new(0)),
            }) as Arc<dyn ModelBackend>]),
            splitter: Some(Arc::new(PassThroughSplitter)),
            ..TestOverrides::default()
        },
        Arc::new(move |event| {
            let _ = tx.send(event.clone());
        }),
    );
    (dir, runtime, hotkeys, listen_rx, injector, rx)
}

fn wait_for_event(rx: &Receiver<RuntimeEvent>, predicate: impl Fn(&RuntimeEvent) -> bool) {
    let deadline = Instant::now() + event_wait();
    while Instant::now() < deadline {
        let left = deadline.saturating_duration_since(Instant::now());
        let event = rx.recv_timeout(left).expect("timed out waiting for event");
        if predicate(&event) {
            return;
        }
    }
    panic!("expected runtime event did not arrive");
}

fn wait_for_listen_attempt(rx: &Receiver<usize>, target: usize) {
    let deadline = Instant::now() + event_wait();
    while Instant::now() < deadline {
        let left = deadline.saturating_duration_since(Instant::now());
        if rx
            .recv_timeout(left)
            .expect("timed out waiting for listen attempt")
            >= target
        {
            return;
        }
    }
    panic!("expected listen attempt {target} did not happen");
}

#[test]
fn watching_stopped_auto_recovers_after_backoff_and_restores_dictation() {
    let (_dir, runtime, hotkeys, listen_rx, injector, rx) =
        start_recovery_runtime("runtime-shortcut-auto-recover", fast_recovery_config());
    let binding = HotkeyBinding::standalone_modifier(
        ShortcutId::new(DICTATE_SHORTCUT_ID),
        ModifierKey::RightControl,
        HotkeyTriggerMode::ToggleOnPress,
    );
    runtime.configure(setup_with_hotkey(binding));
    wait_for_event(&rx, |ev| matches!(ev, RuntimeEvent::ModelLoaded(_)));
    wait_for_listen_attempt(&listen_rx, 1);
    assert!(hotkeys.is_listening());

    hotkeys.simulate_watching_stopped();
    wait_for_listen_attempt(&listen_rx, 2);
    assert!(hotkeys.is_listening());

    assert!(
        rx.recv_timeout(quiet_wait()).is_err(),
        "immediate silent recovery must not emit ShortcutsStopped"
    );

    hotkeys.press(ShortcutState::Pressed, 0);
    hotkeys.press(ShortcutState::Released, 1);
    wait_for_event(&rx, |ev| matches!(ev, RuntimeEvent::Listening(_)));
    hotkeys.press(ShortcutState::Pressed, 2);
    hotkeys.press(ShortcutState::Released, 3);
    wait_for_event(&rx, |ev| {
        matches!(ev, RuntimeEvent::Dictation(PipelineEvent::Completed { .. }))
    });
    assert_eq!(injector.take(), vec!["recovered ok".to_owned()]);
}

#[test]
fn watching_stopped_retries_with_backoff_notifies_once_and_recovers_when_available() {
    let config = fast_recovery_config();
    let initial_delay = Duration::from_millis(config.shortcut_recovery.initial_delay_ms);
    let (_dir, runtime, hotkeys, listen_rx, _injector, rx) =
        start_recovery_runtime("runtime-shortcut-backoff", config);
    let binding = HotkeyBinding::standalone_modifier(
        ShortcutId::new(DICTATE_SHORTCUT_ID),
        ModifierKey::RightControl,
        HotkeyTriggerMode::ToggleOnPress,
    );
    runtime.configure(setup_with_hotkey(binding));
    wait_for_event(&rx, |ev| matches!(ev, RuntimeEvent::ModelLoaded(_)));
    wait_for_listen_attempt(&listen_rx, 1);

    hotkeys.queue_listen_outcomes([
        Err(AppError::permission_denied(
            Some(PermissionKind::Accessibility),
            "accessibility revoked",
        )),
        Err(AppError::hotkey("hook install temporarily failed")),
        Ok(()),
    ]);
    hotkeys.simulate_watching_stopped();

    wait_for_listen_attempt(&listen_rx, 4);
    assert!(hotkeys.is_listening());

    let mut stopped_count = 0usize;
    while let Ok(ev) = rx.recv_timeout(quiet_wait()) {
        if matches!(ev, RuntimeEvent::ShortcutsStopped) {
            stopped_count += 1;
        }
    }
    assert_eq!(stopped_count, 1);

    let times = hotkeys.listen_timestamps();
    assert_eq!(times.len(), 4);
    let gap_after_first_fail = times[2].saturating_duration_since(times[1]);
    let gap_after_second_fail = times[3].saturating_duration_since(times[2]);
    assert!(
        gap_after_first_fail >= initial_delay,
        "backoff after first failure was too short: {gap_after_first_fail:?}"
    );
    assert!(
        gap_after_second_fail >= initial_delay,
        "backoff after second failure was too short: {gap_after_second_fail:?}"
    );
}

#[test]
fn wayland_portal_denial_stops_auto_recovery_until_reconfigured() {
    let (_dir, runtime, hotkeys, listen_rx, _injector, rx) =
        start_recovery_runtime("runtime-shortcut-wayland-denied", fast_recovery_config());
    let binding = HotkeyBinding::standalone_modifier(
        ShortcutId::new(DICTATE_SHORTCUT_ID),
        ModifierKey::RightControl,
        HotkeyTriggerMode::ToggleOnPress,
    );
    runtime.configure(setup_with_hotkey(binding.clone()));
    wait_for_event(&rx, |ev| matches!(ev, RuntimeEvent::ModelLoaded(_)));
    wait_for_listen_attempt(&listen_rx, 1);

    hotkeys.queue_listen_outcomes([Err(AppError::permission_denied(
        Some(PermissionKind::PortalGlobalShortcuts),
        "portal denied by user",
    ))]);
    hotkeys.simulate_watching_stopped();

    wait_for_listen_attempt(&listen_rx, 2);
    wait_for_event(&rx, |ev| {
        matches!(
            ev,
            RuntimeEvent::Failed(err)
                if err.kind == ErrorKind::PermissionDenied(Some(PermissionKind::PortalGlobalShortcuts))
        )
    });

    assert!(
        listen_rx.recv_timeout(quiet_wait()).is_err(),
        "portal permission denial must stop automatic retries"
    );
    assert_eq!(hotkeys.listen_calls(), 2);

    runtime.configure(setup_with_hotkey(binding));
    wait_for_listen_attempt(&listen_rx, 3);
    assert!(hotkeys.is_listening());
}

#[test]
fn pausing_shortcuts_cancels_pending_recovery_until_resumed() {
    let mut config = fast_recovery_config();
    config.shortcut_recovery.initial_delay_ms = PAUSE_CANCEL_DELAY_MS;
    config.shortcut_recovery.max_delay_ms = PAUSE_CANCEL_DELAY_MS;
    let (_dir, runtime, hotkeys, listen_rx, _injector, rx) =
        start_recovery_runtime("runtime-shortcut-pause-cancels-recovery", config);
    let binding = HotkeyBinding::standalone_modifier(
        ShortcutId::new(DICTATE_SHORTCUT_ID),
        ModifierKey::RightControl,
        HotkeyTriggerMode::ToggleOnPress,
    );
    runtime.configure(setup_with_hotkey(binding));
    wait_for_event(&rx, |ev| matches!(ev, RuntimeEvent::ModelLoaded(_)));
    wait_for_listen_attempt(&listen_rx, 1);

    hotkeys.simulate_watching_stopped();
    runtime.pause_shortcuts().unwrap();

    assert!(
        listen_rx.recv_timeout(Duration::from_secs(1)).is_err(),
        "recovery must not run while shortcuts are paused"
    );
    assert!(!hotkeys.is_listening());
    assert_eq!(hotkeys.listen_calls(), 1);

    runtime.resume_shortcuts().unwrap();
    wait_for_listen_attempt(&listen_rx, 2);
    assert!(hotkeys.is_listening());
}
