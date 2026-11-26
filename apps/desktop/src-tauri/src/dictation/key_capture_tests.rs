use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use asr_cloud::CloudAsrConfig;
use asr_local::RecognitionTuning;
use audio::AudioConfig;
use configuration::ProductConfig;
use dictation_api::{
    AudioCaptureSession, AudioSource, HotkeySource, KeyCaptureListener, ShortcutListener,
    TextInjector,
};
use dictation_types::{
    AppError, AppResult, AudioCaptureConfig, AudioDevice, ErrorKind, HotkeyBinding,
    HotkeyTriggerMode, InsertMethod, InsertOutcome, KeyCode, Languages, ModifierKey,
    PermissionKind, ShortcutId, UserSettings,
};
use llm_cloud::CloudLlmConfig;
use llm_local::LlmLocalConfig;
use model_store::{LocalModelStore, ModelCatalog, ModelsConfig};
use pipeline::PipelineConfig;
use runtime::{DictationRuntime, DictationSetup, RuntimeConfig, RuntimeDeps};
use serde_json::json;

use super::*;

#[derive(Default)]
pub(in crate::dictation) struct TrackingGlobeGuard {
    held: AtomicBool,
    release_calls: AtomicUsize,
}

impl TrackingGlobeGuard {
    pub(in crate::dictation) fn is_held(&self) -> bool {
        self.held.load(Ordering::SeqCst)
    }
}

impl GlobeGuard for TrackingGlobeGuard {
    fn hold(&self) -> AppResult<()> {
        self.held.store(true, Ordering::SeqCst);
        Ok(())
    }

    fn release(&self) {
        self.held.store(false, Ordering::SeqCst);
        self.release_calls.fetch_add(1, Ordering::SeqCst);
    }
}

struct StubAudio;

impl AudioSource for StubAudio {
    fn list_devices(&self) -> AppResult<Vec<AudioDevice>> {
        Ok(Vec::new())
    }

    fn start_capture(&self, _cfg: AudioCaptureConfig) -> AppResult<Box<dyn AudioCaptureSession>> {
        Err(AppError::unsupported("unused in key capture test"))
    }
}

struct StubInjector;

impl TextInjector for StubInjector {
    fn insert(&self, _text: &str, method: InsertMethod) -> AppResult<InsertOutcome> {
        Ok(InsertOutcome::success(method))
    }
}

pub(in crate::dictation) struct TrackingHotkeys {
    capture_listener: Mutex<Option<KeyCaptureListener>>,
    listening: AtomicBool,
    fail_capture: bool,
    listen_calls: AtomicUsize,
    stop_capture_calls: AtomicUsize,
    listened_tx: Mutex<Sender<()>>,
}

impl TrackingHotkeys {
    fn new(fail_capture: bool) -> (Arc<Self>, Receiver<()>) {
        let (tx, rx) = channel();
        let source = Arc::new(Self {
            capture_listener: Mutex::new(None),
            listening: AtomicBool::new(false),
            fail_capture,
            listen_calls: AtomicUsize::new(0),
            stop_capture_calls: AtomicUsize::new(0),
            listened_tx: Mutex::new(tx),
        });
        (source, rx)
    }

    pub(in crate::dictation) fn is_listening(&self) -> bool {
        self.listening.load(Ordering::SeqCst)
    }

    fn emit_capture_stopped(&self) {
        let listener = self.capture_listener.lock().unwrap().take();
        if let Some(mut listener) = listener {
            listener(KeyCaptureNotice::CaptureStopped);
        }
    }
}

impl HotkeySource for TrackingHotkeys {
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
        self.listening.store(true, Ordering::SeqCst);
        self.listen_calls.fetch_add(1, Ordering::SeqCst);
        let _ = self.listened_tx.lock().unwrap().send(());
        Ok(())
    }

    fn stop_listening(&self) -> AppResult<()> {
        self.listening.store(false, Ordering::SeqCst);
        Ok(())
    }

    fn start_key_capture(&self, listener: KeyCaptureListener) -> AppResult<()> {
        if self.fail_capture {
            return Err(AppError::permission_denied(
                Some(PermissionKind::Accessibility),
                "accessibility permission denied",
            ));
        }
        *self.capture_listener.lock().unwrap() = Some(listener);
        Ok(())
    }

    fn stop_key_capture(&self) -> AppResult<()> {
        *self.capture_listener.lock().unwrap() = None;
        self.stop_capture_calls.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

pub(in crate::dictation) struct TestRuntime {
    dir: PathBuf,
    pub(in crate::dictation) runtime: Arc<DictationRuntime>,
    pub(in crate::dictation) hotkeys: Arc<TrackingHotkeys>,
    pub(in crate::dictation) recording_globe: Arc<RecordingGlobeState>,
    pub(in crate::dictation) globe: Arc<TrackingGlobeGuard>,
}

impl TestRuntime {
    pub(in crate::dictation) fn globe(&self) -> Option<&dyn GlobeGuard> {
        Some(&*self.globe)
    }

    pub(in crate::dictation) fn begin_recording(
        &self,
        listener: KeyCaptureListener,
    ) -> AppResult<()> {
        begin_recording_session(&self.runtime, &self.recording_globe, self.globe(), listener)
    }

    fn stop_if_active(&self) -> bool {
        stop_recording_if_active(&self.runtime, &self.recording_globe, self.globe())
    }
}

impl Drop for TestRuntime {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

pub(in crate::dictation) fn start_test_runtime(label: &str, fail_capture: bool) -> TestRuntime {
    let dir = std::env::temp_dir().join(format!("voicedeck-{label}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let product = ProductConfig::from_json(super::super::PRODUCT_FILE).unwrap();
    let catalog = ModelCatalog::from_json(super::super::CATALOG_FILE).unwrap();
    let models_config = product.package::<ModelsConfig>().unwrap();
    let models = Arc::new(
        LocalModelStore::new(
            catalog.clone(),
            dir.join("models"),
            &models_config.download,
            Vec::new(),
        )
        .unwrap(),
    );
    let (hotkeys, listened_rx) = TrackingHotkeys::new(fail_capture);
    let runtime = Arc::new(DictationRuntime::start(
        RuntimeDeps {
            audio: Arc::new(StubAudio),
            system_audio: None,
            injector: Arc::new(StubInjector),
            hotkeys: Arc::clone(&hotkeys) as Arc<dyn HotkeySource>,
            models,
            secrets: None,
            catalog,
            workers: BTreeMap::new(),
            llm_helpers: BTreeMap::new(),
            llm_config: product.package::<LlmLocalConfig>().unwrap(),
            cloud_llm_config: product.package::<CloudLlmConfig>().unwrap(),
            cloud_config: product.package::<CloudAsrConfig>().unwrap(),
            pipeline_config: product.package::<PipelineConfig>().unwrap(),
            audio_config: product.package::<AudioConfig>().unwrap(),
            recognition: product.package::<RecognitionTuning>().unwrap(),
            config: product.package::<RuntimeConfig>().unwrap(),
            history: None,
            recordings_dir: None,
            learning: None,
            audio_muter: None,
            sound_cues: None,
        },
        Arc::new(|_| {}),
    ));

    let mut settings = UserSettings::new(Languages::parse("en").unwrap());
    settings.hotkeys = vec![HotkeyBinding::standalone_modifier(
        ShortcutId::new("dictate"),
        ModifierKey::RightAlt,
        HotkeyTriggerMode::ToggleOnPress,
    )];
    runtime.configure(DictationSetup {
        settings,
        fillers: None,
        terms: Vec::new(),
        correction_prompt: None,
        correction_dictionary_template: None,
        modes: Vec::new(),
        cloud_asrs: Vec::new(),
        custom_llms: Vec::new(),
        learning_enabled: false,
    });
    listened_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("runtime must start listening for configured shortcut");

    let recording_globe = Arc::new(RecordingGlobeState::default());
    let globe = Arc::new(TrackingGlobeGuard::default());
    recording_globe.sync_bindings(false, Some(&*globe));

    TestRuntime {
        dir,
        runtime,
        hotkeys,
        recording_globe,
        globe,
    }
}

#[test]
fn serializes_modifier_key_and_stopped_capture_notices() {
    let to_json = |notice| serde_json::to_value(ShortcutCaptureEvent::from(&notice)).unwrap();

    assert_eq!(
        to_json(KeyCaptureNotice::Key(KeyCaptureEvent {
            key: CapturedKey::Modifier(ModifierKey::Fn),
            pressed: true,
            held_modifiers: vec![ModifierKey::Fn],
            repeat: false,
        })),
        json!({ "kind": "modifier", "modifier": "fn", "pressed": true, "heldModifiers": ["fn"], "repeat": false })
    );
    assert_eq!(
        to_json(KeyCaptureNotice::Key(KeyCaptureEvent {
            key: CapturedKey::Key(KeyCode::Space),
            pressed: true,
            held_modifiers: vec![ModifierKey::Fn, ModifierKey::LeftShift],
            repeat: false,
        })),
        json!({ "kind": "key", "key": "space", "pressed": true, "heldModifiers": ["fn", "left-shift"], "repeat": false })
    );
    assert_eq!(
        to_json(KeyCaptureNotice::Key(KeyCaptureEvent {
            key: CapturedKey::Key(KeyCode::Named("ArrowLeft".to_owned())),
            pressed: false,
            held_modifiers: vec![ModifierKey::RightAlt],
            repeat: false,
        })),
        json!({ "kind": "key", "key": "ArrowLeft", "pressed": false, "heldModifiers": ["right-alt"], "repeat": false })
    );
    assert_eq!(
        to_json(KeyCaptureNotice::CaptureStopped),
        json!({ "kind": "stopped" })
    );
}

#[test]
fn recording_globe_state_holds_during_recording_and_respects_bound_standalone_fn() {
    let state = RecordingGlobeState::default();
    let globe = TrackingGlobeGuard::default();

    state.sync_bindings(false, Some(&globe));
    assert!(!globe.is_held());
    state.begin_recording(Some(&globe));
    assert!(globe.is_held());
    state.end_recording(Some(&globe));
    assert!(!globe.is_held());

    state.begin_recording(Some(&globe));
    state.sync_bindings(true, Some(&globe));
    state.end_recording(Some(&globe));
    assert!(globe.is_held());

    state.begin_recording(Some(&globe));
    state.sync_bindings(false, Some(&globe));
    assert!(globe.is_held());
    state.end_recording(Some(&globe));
    assert!(!globe.is_held());

    state.sync_bindings(true, Some(&globe));
    assert!(globe.is_held());
    state.clear(Some(&globe));
    assert!(!globe.is_held());
}

#[cfg(target_os = "macos")]
#[test]
fn cancelling_recording_midway_restores_original_macos_globe_setting() {
    use platform_macos::{FnUsage, GlobeAction};

    struct FakeFnUsage {
        value: Arc<Mutex<Option<i32>>>,
        stored: AtomicBool,
    }

    impl FnUsage for FakeFnUsage {
        fn get(&self) -> Option<i32> {
            *self.value.lock().unwrap()
        }
        fn set(&self, value: i32) {
            *self.value.lock().unwrap() = Some(value);
        }
        fn is_stored(&self) -> bool {
            self.stored.load(Ordering::SeqCst)
        }
        fn forget(&self) {
            self.stored.store(false, Ordering::SeqCst);
        }
    }

    struct FakeGlobeGuard(GlobeAction<FakeFnUsage>);

    impl GlobeGuard for FakeGlobeGuard {
        fn hold(&self) -> AppResult<()> {
            self.0.hold()
        }
        fn release(&self) {
            self.0.release();
        }
    }

    let record = std::env::temp_dir().join(format!(
        "voicedeck-globe-cancel-restores-setting-{}.json",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&record);
    let setting_value = Arc::new(Mutex::new(Some(2)));
    let usage = FakeFnUsage {
        value: Arc::clone(&setting_value),
        stored: AtomicBool::new(true),
    };
    let guard = FakeGlobeGuard(GlobeAction::new(usage, record.clone()));
    let state = RecordingGlobeState::default();

    state.sync_bindings(false, Some(&guard));
    assert_eq!(*setting_value.lock().unwrap(), Some(2));
    assert!(!record.exists());

    state.begin_recording(Some(&guard));
    assert!(state.is_recording());
    assert_eq!(*setting_value.lock().unwrap(), Some(0));
    assert!(record.exists());

    state.end_recording(Some(&guard));
    assert!(!state.is_recording());
    assert_eq!(*setting_value.lock().unwrap(), Some(2));
    assert!(!record.exists());

    state.begin_recording(Some(&guard));
    state.sync_bindings(true, Some(&guard));
    state.end_recording(Some(&guard));
    assert_eq!(*setting_value.lock().unwrap(), Some(0));
    assert!(record.exists());

    state.clear(Some(&guard));
    assert_eq!(*setting_value.lock().unwrap(), Some(2));
    assert!(!record.exists());
}

#[test]
fn window_hide_during_web_fallback_session_resumes_shortcuts_and_restores_globe() {
    let harness = start_test_runtime("web-fallback-window-hide", true);
    assert!(harness.hotkeys.is_listening());
    assert!(!harness.globe.is_held());

    let assert_window_hide_stops = |expected_globe_held: bool| {
        assert!(harness.stop_if_active());
        assert!(!harness.recording_globe.is_recording());
        assert!(harness.hotkeys.is_listening());
        assert_eq!(harness.globe.is_held(), expected_globe_held);
    };

    let err = harness
        .begin_recording(Box::new(|_| {}))
        .expect_err("capture startup failure must propagate");
    assert_eq!(
        err.kind,
        ErrorKind::PermissionDenied(Some(PermissionKind::Accessibility))
    );
    assert!(!harness.hotkeys.is_listening());
    assert!(harness.recording_globe.is_recording());
    assert_window_hide_stops(false);

    let _ = harness.begin_recording(Box::new(|_| {}));
    assert!(!harness.hotkeys.is_listening());
    harness.recording_globe.sync_bindings(true, harness.globe());
    assert_window_hide_stops(true);

    harness
        .recording_globe
        .sync_bindings(false, harness.globe());
    begin_web_recording_session(&harness.runtime, &harness.recording_globe, harness.globe())
        .unwrap();
    assert!(!harness.hotkeys.is_listening());
    assert!(harness.recording_globe.is_recording());
    assert_window_hide_stops(false);
}

#[test]
fn capture_stopped_emits_stopped_to_ui_and_resumes_shortcuts_and_globe_once() {
    let harness = start_test_runtime("capture-stopped-once", false);
    let listens_before_record = harness.hotkeys.listen_calls.load(Ordering::SeqCst);
    let releases_before_record = harness.globe.release_calls.load(Ordering::SeqCst);

    let emitted = Arc::new(Mutex::new(Vec::new()));
    let emitted_cb = Arc::clone(&emitted);
    let runtime_cb = Arc::clone(&harness.runtime);
    let recording_cb = Arc::clone(&harness.recording_globe);
    let globe_cb = Arc::clone(&harness.globe);

    harness
        .begin_recording(Box::new(move |notice| {
            handle_capture_notice(
                &notice,
                |view| emitted_cb.lock().unwrap().push(view),
                || {
                    let _ = finish_recording(&runtime_cb, &recording_cb, Some(&*globe_cb));
                },
            );
        }))
        .unwrap();
    assert!(!harness.hotkeys.is_listening());
    assert!(harness.globe.is_held());

    harness.hotkeys.emit_capture_stopped();

    assert_eq!(
        *emitted.lock().unwrap(),
        vec![ShortcutCaptureEvent::Stopped],
        "CaptureStopped must emit ShortcutCaptureEvent::Stopped to the frontend"
    );

    finish_recording(&harness.runtime, &harness.recording_globe, harness.globe()).unwrap();

    assert!(!harness.recording_globe.is_recording());
    assert!(harness.hotkeys.is_listening());
    assert!(!harness.globe.is_held());
    assert_eq!(
        harness.hotkeys.listen_calls.load(Ordering::SeqCst),
        listens_before_record + 1
    );
    assert_eq!(harness.hotkeys.stop_capture_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        harness.globe.release_calls.load(Ordering::SeqCst),
        releases_before_record + 1
    );
}
