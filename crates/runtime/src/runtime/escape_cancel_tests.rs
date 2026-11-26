use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use asr_cloud::CloudAsrConfig;
use asr_local::{ModelBackend, RecognitionTuning};
use audio::AudioConfig;
use dictation_api::{AudioSource, HotkeySource, ModelStore, ShortcutListener, TextInjector};
use dictation_types::{
    AppError, AppResult, HotkeyBinding, HotkeyNotice, HotkeyTriggerMode, InsertMethod, KeyCode,
    Language, Languages, ModelDescriptor, ModelId, ModelKind, ModifierKey, OutputTiming,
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
use crate::{RuntimeConfig, RuntimeDeps};

const ASR_MODEL_ID: &str = "asr-escape-cancel-test";

const EVENT_WAIT: Duration = Duration::from_secs(4);

fn event_wait() -> Duration {
    EVENT_WAIT
}

/// Mimics a Wayland GlobalShortcuts portal: accepts chord bindings but rejects bare Escape.
struct NoEscapeHotkeys {
    listener: Mutex<Option<ShortcutListener>>,
    escape_register_attempts: AtomicUsize,
    escape_unregister_calls: AtomicUsize,
}

impl NoEscapeHotkeys {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            listener: Mutex::new(None),
            escape_register_attempts: AtomicUsize::new(0),
            escape_unregister_calls: AtomicUsize::new(0),
        })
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
}

impl HotkeySource for NoEscapeHotkeys {
    fn register(&self, binding: HotkeyBinding) -> AppResult<()> {
        if binding.modifiers.is_empty() && binding.key == Some(KeyCode::Escape) {
            self.escape_register_attempts.fetch_add(1, Ordering::SeqCst);
            return Err(AppError::validation(
                "portal does not support standalone Escape shortcuts",
            ));
        }
        Ok(())
    }

    fn unregister(&self, id: &ShortcutId) -> AppResult<bool> {
        if id.as_str() == CANCEL_SHORTCUT {
            self.escape_unregister_calls.fetch_add(1, Ordering::SeqCst);
        }
        Ok(false)
    }

    fn clear(&self) -> AppResult<()> {
        Ok(())
    }

    fn list_bindings(&self) -> AppResult<Vec<HotkeyBinding>> {
        Ok(Vec::new())
    }

    fn listen(&self, listener: ShortcutListener) -> AppResult<()> {
        *self.listener.lock().unwrap() = Some(listener);
        Ok(())
    }

    fn stop_listening(&self) -> AppResult<()> {
        *self.listener.lock().unwrap() = None;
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

fn wait_until_completed(rx: &Receiver<RuntimeEvent>) -> Vec<RuntimeEvent> {
    let mut seen = Vec::new();
    let deadline = std::time::Instant::now() + event_wait();
    while std::time::Instant::now() < deadline {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        let event = rx
            .recv_timeout(left)
            .expect("timed out waiting for dictation to complete");
        let done = matches!(
            event,
            RuntimeEvent::Dictation(PipelineEvent::Completed { .. })
        );
        seen.push(event);
        if done {
            return seen;
        }
    }
    panic!("dictation did not complete; saw {seen:?}");
}

#[test]
fn rejecting_bare_escape_during_recording_does_not_fail_or_interrupt_dictation() {
    let dir = TempDir::new("runtime-escape-cancel");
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
    let hotkeys = NoEscapeHotkeys::new();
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
            config: RuntimeConfig::bundled().unwrap(),
            history: None,
            recordings_dir: None,
            learning: None,
            audio_muter: None,
            sound_cues: None,
        },
        TestOverrides {
            backends: Some(vec![Arc::new(StubBackend {
                text: "hello wayland".to_owned(),
                loads: Arc::new(AtomicUsize::new(0)),
            }) as Arc<dyn ModelBackend>]),
            splitter: Some(Arc::new(PassThroughSplitter)),
            ..TestOverrides::default()
        },
        Arc::new(move |event| {
            let _ = tx.send(event.clone());
        }),
    );

    let mut settings = UserSettings::new(Languages::parse("en").unwrap());
    settings.asr_model_id = Some(ModelId::new(ASR_MODEL_ID));
    settings.recording_source = Some(RecordingSource::Microphone);
    settings.insert_method = Some(InsertMethod::SimulatedTyping);
    settings.output_timing = Some(OutputTiming::AtTheEnd);
    settings.hotkeys = vec![HotkeyBinding::combination(
        ShortcutId::new(DICTATE_SHORTCUT_ID),
        vec![ModifierKey::LeftControl, ModifierKey::LeftAlt],
        KeyCode::Space,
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

    loop {
        match rx.recv_timeout(event_wait()).expect("model load event") {
            RuntimeEvent::ModelLoaded(_) => break,
            RuntimeEvent::Failed(err) => panic!("unexpected failure during setup: {err}"),
            _ => {}
        }
    }

    hotkeys.press(ShortcutState::Pressed, 0);
    hotkeys.press(ShortcutState::Released, 1);
    loop {
        match rx.recv_timeout(event_wait()).expect("listening event") {
            RuntimeEvent::Listening(_) => break,
            RuntimeEvent::Failed(err) => panic!("Escape rejection must not fail recording: {err}"),
            _ => {}
        }
    }

    hotkeys.press(ShortcutState::Pressed, 2);
    hotkeys.press(ShortcutState::Released, 3);

    let events = wait_until_completed(&rx);
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, RuntimeEvent::Failed(_))),
        "no RuntimeEvent::Failed may be emitted when Escape cancel is unsupported: {events:?}"
    );
    assert_eq!(injector.take(), vec!["hello wayland".to_owned()]);
    assert_eq!(hotkeys.escape_register_attempts.load(Ordering::SeqCst), 1);
    assert_eq!(
        hotkeys.escape_unregister_calls.load(Ordering::SeqCst),
        0,
        "must not attempt to unregister an Escape binding that was never registered"
    );
}
