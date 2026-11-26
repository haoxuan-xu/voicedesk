use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use asr_cloud::CloudAsrConfig;
use asr_local::{ModelBackend, RecognitionTuning};
use audio::AudioConfig;
use dictation_api::{AudioCaptureSession, AudioSource, HotkeySource, ModelStore, TextInjector};
use dictation_types::{
    AppError, AppResult, AudioCaptureConfig, AudioDevice, DeviceId, ErrorKind, HotkeyBinding,
    HotkeyTriggerMode, InsertMethod, KeyCode, Language, Languages, ModelDescriptor, ModelId,
    ModelKind, OutputTiming, PermissionKind, PlatformTarget, ProviderId, RecordingSource,
    ShortcutId, ShortcutState, UserSettings,
};
use llm_cloud::CloudLlmConfig;
use llm_local::LlmLocalConfig;
use model_store::{LocalModelStore, ModelCatalog, ModelsConfig};
use pipeline::{PipelineConfig, PipelineEvent};

use super::llm_tests::fakes::{
    ASR_ENGINE_ID, DICTATE_SHORTCUT_ID, DrivenHotkeys, FixedAudio, PassThroughSplitter,
    RecordingInjector, StubBackend, TempDir,
};
use super::{DictationRuntime, DictationSetup, RuntimeEvent, TestOverrides};
use crate::{RuntimeConfig, RuntimeDeps};

const ASR_MODEL_ID: &str = "asr-audio-source-test";

struct SpyAudioSource {
    calls: Mutex<Vec<AudioCaptureConfig>>,
    failure: Mutex<Option<AppError>>,
}

impl SpyAudioSource {
    fn ok() -> Arc<Self> {
        Arc::new(Self {
            calls: Mutex::new(Vec::new()),
            failure: Mutex::new(None),
        })
    }

    fn failing(error: AppError) -> Arc<Self> {
        Arc::new(Self {
            calls: Mutex::new(Vec::new()),
            failure: Mutex::new(Some(error)),
        })
    }

    fn set_failure(&self, error: Option<AppError>) {
        *self.failure.lock().unwrap() = error;
    }

    fn calls(&self) -> Vec<AudioCaptureConfig> {
        self.calls.lock().unwrap().clone()
    }
}

impl AudioSource for SpyAudioSource {
    fn list_devices(&self) -> AppResult<Vec<AudioDevice>> {
        if let Some(error) = self.failure.lock().unwrap().clone() {
            return Err(error);
        }
        Ok(Vec::new())
    }

    fn start_capture(&self, config: AudioCaptureConfig) -> AppResult<Box<dyn AudioCaptureSession>> {
        self.calls.lock().unwrap().push(config.clone());
        if let Some(error) = self.failure.lock().unwrap().clone() {
            return Err(error);
        }
        FixedAudio.start_capture(config)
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

fn setup(source: Option<RecordingSource>, mic: Option<&str>) -> DictationSetup {
    let mut settings = UserSettings::new(Languages::parse("en").unwrap());
    settings.asr_model_id = Some(ModelId::new(ASR_MODEL_ID));
    settings.recording_source = source;
    settings.preferred_device_id = mic.map(DeviceId::new);
    settings.insert_method = Some(InsertMethod::CopyOnly);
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
        terms: Vec::new(),
        correction_prompt: None,
        correction_dictionary_template: None,
        modes: Vec::new(),
        cloud_asrs: Vec::new(),
        custom_llms: Vec::new(),
        learning_enabled: false,
    }
}

const EVENT_WAIT: Duration = Duration::from_secs(4);

fn wait_for<T>(rx: &Receiver<RuntimeEvent>, mut pick: impl FnMut(RuntimeEvent) -> Option<T>) -> T {
    loop {
        let event = rx
            .recv_timeout(EVENT_WAIT)
            .expect("timed out waiting for runtime event");
        if let Some(found) = pick(event) {
            return found;
        }
    }
}

fn tap(hotkeys: &DrivenHotkeys, at_ms: u64) {
    hotkeys.press(ShortcutState::Pressed, at_ms);
    hotkeys.press(ShortcutState::Released, at_ms + 1);
}

fn complete_dictation(hotkeys: &DrivenHotkeys, rx: &Receiver<RuntimeEvent>, ts: &mut u64) {
    tap(hotkeys, *ts);
    *ts += 2;
    wait_for(rx, |event| match event {
        RuntimeEvent::Listening(_) => Some(()),
        RuntimeEvent::Failed(error) => panic!("unexpected runtime failure: {error}"),
        _ => None,
    });
    tap(hotkeys, *ts);
    *ts += 2;
    wait_for(rx, |event| match event {
        RuntimeEvent::Dictation(PipelineEvent::Completed { .. }) => Some(()),
        RuntimeEvent::Dictation(PipelineEvent::Failed { error, .. }) => {
            panic!("unexpected pipeline failure: {error}")
        }
        RuntimeEvent::Failed(error) => panic!("unexpected runtime failure: {error}"),
        _ => None,
    });
}

fn start_harness(
    label: &str,
    microphone: Arc<SpyAudioSource>,
    system_audio: Option<Arc<SpyAudioSource>>,
) -> (
    TempDir,
    DictationRuntime,
    Arc<DrivenHotkeys>,
    Arc<RecordingInjector>,
    Arc<AtomicUsize>,
    Receiver<RuntimeEvent>,
) {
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
    let loads = Arc::new(AtomicUsize::new(0));
    let backend: Arc<dyn ModelBackend> = Arc::new(StubBackend {
        text: "Captured speech".to_owned(),
        loads: Arc::clone(&loads),
    });
    let deps = RuntimeDeps {
        audio: microphone as Arc<dyn AudioSource>,
        system_audio: system_audio.map(|source| source as Arc<dyn AudioSource>),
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
    };
    let (tx, rx) = channel();
    let runtime = DictationRuntime::start_with_overrides(
        deps,
        TestOverrides {
            specs: None,
            backends: Some(vec![backend]),
            splitter: Some(Arc::new(PassThroughSplitter)),
            llm_resolver: None,
            cloud_engine_factory: None,
            clock: None,
        },
        Arc::new(move |event| {
            let _ = tx.send(event.clone());
        }),
    );
    (dir, runtime, hotkeys, injector, loads, rx)
}

#[test]
fn recording_source_selects_configured_source_and_switches_on_next_dictation() {
    let mic = SpyAudioSource::ok();
    let system = SpyAudioSource::ok();
    let (_dir, runtime, hotkeys, injector, loads, rx) = start_harness(
        "audio-source-switch",
        Arc::clone(&mic),
        Some(Arc::clone(&system)),
    );
    let mut ts = 1;

    runtime.configure(setup(Some(RecordingSource::Microphone), Some("usb-mic")));
    wait_for(&rx, |event| {
        matches!(event, RuntimeEvent::ModelLoaded(_)).then_some(())
    });

    complete_dictation(&hotkeys, &rx, &mut ts);
    assert_eq!(injector.take(), ["Captured speech"]);
    assert_eq!(mic.calls().len(), 1);
    assert_eq!(mic.calls()[0].device_id, Some(DeviceId::new("usb-mic")));
    assert!(mic.calls()[0].fall_back_to_default);
    assert!(system.calls().is_empty());

    tap(&hotkeys, ts);
    ts += 2;
    wait_for(&rx, |event| {
        matches!(event, RuntimeEvent::Listening(_)).then_some(())
    });
    assert_eq!(mic.calls().len(), 2);
    assert!(system.calls().is_empty());

    runtime.configure(setup(Some(RecordingSource::SystemAudio), Some("usb-mic")));

    tap(&hotkeys, ts);
    ts += 2;
    wait_for(&rx, |event| match event {
        RuntimeEvent::Dictation(PipelineEvent::Completed { .. }) => Some(()),
        RuntimeEvent::Dictation(PipelineEvent::Cancelled { .. }) => {
            panic!("changing recording source must not cancel an active recording")
        }
        RuntimeEvent::Failed(error) => panic!("unexpected runtime failure: {error}"),
        _ => None,
    });
    assert_eq!(injector.take(), ["Captured speech"]);
    assert_eq!(mic.calls().len(), 2);
    assert!(system.calls().is_empty());

    complete_dictation(&hotkeys, &rx, &mut ts);
    assert_eq!(injector.take(), ["Captured speech"]);
    assert_eq!(mic.calls().len(), 2);
    assert_eq!(system.calls().len(), 1);
    assert_eq!(system.calls()[0].device_id, None);
    assert!(!system.calls()[0].fall_back_to_default);

    runtime.configure(setup(Some(RecordingSource::Microphone), None));
    complete_dictation(&hotkeys, &rx, &mut ts);
    assert_eq!(injector.take(), ["Captured speech"]);
    assert_eq!(mic.calls().len(), 3);
    assert_eq!(mic.calls()[2].device_id, None);
    assert_eq!(system.calls().len(), 1);
    assert_eq!(loads.load(Ordering::SeqCst), 1);
}

#[test]
fn unavailable_or_unselected_recording_source_reports_matching_error_kinds() {
    let mic = SpyAudioSource::ok();
    let system = SpyAudioSource::failing(AppError::unsupported("requires newer macOS"));
    let (_dir, runtime, hotkeys, injector, _loads, rx) = start_harness(
        "audio-source-errors",
        Arc::clone(&mic),
        Some(Arc::clone(&system)),
    );
    let mut ts = 1;

    runtime.configure(setup(None, None));
    wait_for(&rx, |event| {
        matches!(event, RuntimeEvent::ModelLoaded(_)).then_some(())
    });
    tap(&hotkeys, ts);
    ts += 2;
    let err = wait_for(&rx, |event| match event {
        RuntimeEvent::StartFailed(error) => Some(error),
        _ => None,
    });
    assert_eq!(err.kind, ErrorKind::Validation);

    runtime.configure(setup(Some(RecordingSource::SystemAudio), None));
    tap(&hotkeys, ts);
    ts += 2;
    let err = wait_for(&rx, |event| match event {
        RuntimeEvent::StartFailed(error) => Some(error),
        _ => None,
    });
    assert_eq!(err.kind, ErrorKind::Unsupported);

    system.set_failure(Some(AppError::permission_denied(
        Some(PermissionKind::SystemAudio),
        "system audio permission denied",
    )));
    tap(&hotkeys, ts);
    ts += 2;
    let err = wait_for(&rx, |event| match event {
        RuntimeEvent::StartFailed(error) => Some(error),
        _ => None,
    });
    assert_eq!(
        err.kind,
        ErrorKind::PermissionDenied(Some(PermissionKind::SystemAudio))
    );

    system.set_failure(Some(AppError::permission_denied(None, "permission denied")));
    tap(&hotkeys, ts);
    ts += 2;
    let err = wait_for(&rx, |event| match event {
        RuntimeEvent::StartFailed(error) => Some(error),
        _ => None,
    });
    assert_eq!(
        err.kind,
        ErrorKind::PermissionDenied(Some(PermissionKind::SystemAudio))
    );

    system.set_failure(Some(AppError::audio("tap creation failed")));
    tap(&hotkeys, ts);
    ts += 2;
    let err = wait_for(&rx, |event| match event {
        RuntimeEvent::StartFailed(error) => Some(error),
        _ => None,
    });
    assert_eq!(err.kind, ErrorKind::AudioDevice);

    runtime.configure(setup(Some(RecordingSource::Microphone), None));
    complete_dictation(&hotkeys, &rx, &mut ts);
    assert_eq!(injector.take(), ["Captured speech"]);
    assert_eq!(mic.calls().len(), 1);
}

#[test]
fn missing_system_audio_dependency_reports_unsupported() {
    let mic = SpyAudioSource::ok();
    let (_dir, runtime, hotkeys, _injector, _loads, rx) =
        start_harness("audio-source-none", Arc::clone(&mic), None);

    runtime.configure(setup(Some(RecordingSource::SystemAudio), None));
    wait_for(&rx, |event| {
        matches!(event, RuntimeEvent::ModelLoaded(_)).then_some(())
    });

    tap(&hotkeys, 1);
    let err = wait_for(&rx, |event| match event {
        RuntimeEvent::StartFailed(error) => Some(error),
        _ => None,
    });
    assert_eq!(err.kind, ErrorKind::Unsupported);
    assert!(mic.calls().is_empty());
}
