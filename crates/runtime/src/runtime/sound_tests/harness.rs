use std::collections::BTreeMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use asr_cloud::CloudAsrConfig;
use asr_local::{BackendSpec, ModelBackend, RecognitionTuning, SpeechModel};
use audio::AudioConfig;
use dictation_api::{
    AudioCaptureSession, AudioSource, HotkeySource, ModelStore, SoundCuePlayer, SystemAudioMuter,
    TextInjector,
};
use dictation_types::{
    AppError, AppResult, AsrOptions, AudioCaptureConfig, AudioChunk, AudioDevice, CancelToken,
    DeviceId, ErrorKind, HotkeyBinding, HotkeyTriggerMode, InputLevel, InsertMethod, KeyCode,
    Language, Languages, ModelDescriptor, ModelId, ModelKind, OutputTiming, PlatformTarget,
    ProviderId, RecordingSource, ShortcutId, ShortcutState, SoundCue, SoundCuePlayback,
    UserSettings,
};
use llm_cloud::CloudLlmConfig;
use llm_local::LlmLocalConfig;
use model_store::{LocalModelStore, ModelCatalog, ModelsConfig};
use pipeline::PipelineConfig;

use super::super::llm_tests::fakes::{
    ASR_ENGINE_ID, DICTATE_SHORTCUT_ID, DrivenHotkeys, PassThroughSplitter, RecordingInjector,
    TempDir,
};
use super::super::test_overrides::TestOverrides;
use super::super::{DictationRuntime, DictationSetup, RuntimeDeps, RuntimeEvent};
use crate::RuntimeConfig;

pub(super) const MODEL_ID: &str = "sound-test-model";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Step {
    PlayCue {
        cue: SoundCue,
        device: Option<String>,
        volume: u8,
        blocking: bool,
    },
    Mute,
    Restore,
    StartCapture,
    StopCapture,
    CancelCapture,
}

pub(super) type Trace = Arc<Mutex<Vec<Step>>>;

fn push_step(trace: &Trace, step: Step) {
    trace.lock().unwrap().push(step);
}

struct TracingMuter(Trace);

impl SystemAudioMuter for TracingMuter {
    fn mute(&self) -> AppResult<()> {
        push_step(&self.0, Step::Mute);
        Ok(())
    }

    fn restore(&self) -> AppResult<()> {
        push_step(&self.0, Step::Restore);
        Ok(())
    }
}

struct TracingCues(Trace);

impl SoundCuePlayer for TracingCues {
    fn list_output_devices(&self) -> AppResult<Vec<AudioDevice>> {
        Ok(Vec::new())
    }

    fn play(&self, playback: &SoundCuePlayback, blocking: bool) -> AppResult<()> {
        push_step(
            &self.0,
            Step::PlayCue {
                cue: playback.cue,
                device: playback
                    .output_device_id
                    .as_ref()
                    .map(|id| id.as_str().to_owned()),
                volume: playback.volume_percent,
                blocking,
            },
        );
        Ok(())
    }
}

#[derive(Clone, Default)]
pub(super) struct CaptureBehavior {
    pub(super) fail_start: Arc<AtomicBool>,
    pub(super) interrupt_after_start: Arc<AtomicBool>,
}

struct TracingSession {
    trace: Trace,
    active: bool,
    interrupt: Option<AppError>,
    level: InputLevel,
}

impl AudioCaptureSession for TracingSession {
    fn read_chunk(&mut self, wait: Duration) -> AppResult<Option<AudioChunk>> {
        if self.interrupt.is_some() {
            self.active = false;
            return Ok(None);
        }
        std::thread::sleep(wait.min(Duration::from_millis(5)));
        Ok(None)
    }

    fn stop(&mut self) -> AppResult<AudioChunk> {
        self.active = false;
        push_step(&self.trace, Step::StopCapture);
        if let Some(err) = self.interrupt.clone() {
            return Err(err);
        }
        Ok(AudioChunk::new(vec![0.1; 8_000], 16_000, 1))
    }

    fn cancel(&mut self) -> AppResult<()> {
        self.active = false;
        push_step(&self.trace, Step::CancelCapture);
        Ok(())
    }

    fn is_active(&self) -> bool {
        self.active
    }

    fn interruption(&self) -> Option<AppError> {
        self.interrupt.clone()
    }

    fn dropouts(&self) -> u32 {
        0
    }

    fn level(&self) -> InputLevel {
        self.level.clone()
    }
}

struct TracingAudio {
    trace: Trace,
    behavior: CaptureBehavior,
}

impl AudioSource for TracingAudio {
    fn list_devices(&self) -> AppResult<Vec<AudioDevice>> {
        Ok(Vec::new())
    }

    fn start_capture(
        &self,
        _config: AudioCaptureConfig,
    ) -> AppResult<Box<dyn AudioCaptureSession>> {
        push_step(&self.trace, Step::StartCapture);
        if self.behavior.fail_start.load(Ordering::SeqCst) {
            return Err(AppError::audio("microphone is busy"));
        }
        let interrupt = self
            .behavior
            .interrupt_after_start
            .load(Ordering::SeqCst)
            .then(|| AppError::audio("microphone disconnected"));
        Ok(Box::new(TracingSession {
            trace: Arc::clone(&self.trace),
            active: true,
            interrupt,
            level: InputLevel::new(),
        }))
    }
}

struct ToggleableSpeechModel(Arc<AtomicBool>);

impl SpeechModel for ToggleableSpeechModel {
    fn recognise(
        &self,
        _samples: &[f32],
        _sample_rate_hz: u32,
        _opts: &AsrOptions,
        _cancel: &CancelToken,
    ) -> AppResult<String> {
        if self.0.load(Ordering::SeqCst) {
            return Err(AppError::new(ErrorKind::AsrEngine, "engine crashed"));
        }
        Ok("hello".to_owned())
    }
}

struct ToggleableBackend(Arc<AtomicBool>);

impl BackendSpec for ToggleableBackend {
    fn engine_id(&self) -> ProviderId {
        ProviderId::new(ASR_ENGINE_ID)
    }

    fn check(&self, _model: &ModelDescriptor) -> AppResult<()> {
        Ok(())
    }
}

impl ModelBackend for ToggleableBackend {
    fn load(
        &self,
        _model: &ModelDescriptor,
        _dir: &Path,
        _tuning: &RecognitionTuning,
        _cancel: &CancelToken,
    ) -> AppResult<Box<dyn SpeechModel>> {
        Ok(Box::new(ToggleableSpeechModel(Arc::clone(&self.0))))
    }
}

fn test_catalog() -> ModelCatalog {
    let descriptor = ModelDescriptor {
        id: ModelId::new(MODEL_ID),
        name: "Sound Test Model".to_owned(),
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
    ModelCatalog::new(vec![descriptor]).unwrap()
}

pub(super) struct Harness {
    pub(super) _dir: TempDir,
    pub(super) runtime: DictationRuntime,
    pub(super) hotkeys: Arc<DrivenHotkeys>,
    pub(super) rx: Receiver<RuntimeEvent>,
    pub(super) trace: Trace,
    pub(super) capture: CaptureBehavior,
    pub(super) fail_recognise: Arc<AtomicBool>,
}

pub(super) fn start_harness(label: &str, muter: Option<Arc<dyn SystemAudioMuter>>) -> Harness {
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
    let trace: Trace = Arc::new(Mutex::new(Vec::new()));
    let capture = CaptureBehavior::default();
    let fail_recognise = Arc::new(AtomicBool::new(false));
    let audio = Arc::new(TracingAudio {
        trace: Arc::clone(&trace),
        behavior: capture.clone(),
    });
    let system_audio = Arc::new(TracingAudio {
        trace: Arc::clone(&trace),
        behavior: capture.clone(),
    });
    let hotkeys = DrivenHotkeys::new();
    let muter = muter.unwrap_or_else(|| Arc::new(TracingMuter(Arc::clone(&trace))));
    let cues = Arc::new(TracingCues(Arc::clone(&trace)));
    let backend: Arc<dyn ModelBackend> = Arc::new(ToggleableBackend(Arc::clone(&fail_recognise)));
    let deps = RuntimeDeps {
        audio: audio as Arc<dyn AudioSource>,
        system_audio: Some(system_audio as Arc<dyn AudioSource>),
        injector: RecordingInjector::new() as Arc<dyn TextInjector>,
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
        audio_muter: Some(muter),
        sound_cues: Some(cues),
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
    Harness {
        _dir: dir,
        runtime,
        hotkeys,
        rx,
        trace,
        capture,
        fail_recognise,
    }
}

pub(super) fn setup_with(
    model: Option<&str>,
    source: RecordingSource,
    mute: bool,
    cue_enabled: bool,
    output_device: Option<&str>,
    cue_volume: Option<u8>,
) -> DictationSetup {
    let mut settings = UserSettings::new(Languages::parse("en").unwrap());
    settings.asr_model_id = model.map(ModelId::new);
    settings.recording_source = Some(source);
    settings.insert_method = Some(InsertMethod::CopyOnly);
    settings.output_timing = Some(OutputTiming::AtTheEnd);
    settings.mute_other_audio_while_recording = mute;
    settings.sound_cue_enabled = cue_enabled;
    settings.output_device_id = output_device.map(DeviceId::new);
    settings.sound_cue_volume = cue_volume;
    settings.hotkeys = vec![HotkeyBinding::combination(
        ShortcutId::new(DICTATE_SHORTCUT_ID),
        Vec::new(),
        KeyCode::Space,
        HotkeyTriggerMode::ToggleOnPress,
    )];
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

pub(super) fn wait_for<T>(
    rx: &Receiver<RuntimeEvent>,
    mut check: impl FnMut(&RuntimeEvent) -> Option<T>,
) -> T {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        let remaining = deadline
            .checked_duration_since(std::time::Instant::now())
            .expect("timed out waiting for runtime event");
        let event = rx.recv_timeout(remaining).expect("runtime event");
        if let Some(value) = check(&event) {
            return value;
        }
    }
}

pub(super) fn tap_dictate(hotkeys: &DrivenHotkeys, at_ms: u64) {
    hotkeys.press(ShortcutState::Pressed, at_ms);
    hotkeys.press(ShortcutState::Released, at_ms + 1);
}
