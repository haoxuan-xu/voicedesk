use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::Duration;

use asr_cloud::CloudAsrConfig;
use asr_local::RecognitionTuning;
use audio::AudioConfig;
use dictation_api::{
    AudioCaptureSession, AudioSource, HotkeySource, ModelStore, SecretStore, ShortcutListener,
    TextInjector,
};
use dictation_types::{
    AppError, AppResult, AudioCaptureConfig, AudioChunk, AudioDevice, HotkeyBinding, HotkeyNotice,
    HotkeyTriggerMode, InputLevel, InsertMethod, InsertOutcome, KeyCode, Language, Languages,
    LlmCapability, Mode, ModeId, ModelDescriptor, ModelId, ModelKind, OutputTiming, PlatformTarget,
    ProviderId, RecordingSource, ShortcutEvent, ShortcutId, ShortcutState, UserSettings,
};
use llm_cloud::CloudLlmConfig;
use llm_local::LlmLocalConfig;
use llm_local::model_facts as local_facts;
use model_store::{LocalModelStore, ModelCatalog, ModelsConfig};
use pipeline::PipelineConfig;
use runtime::{DictationSetup, ModeSetup, RuntimeConfig, RuntimeDeps};

use super::support::{
    MemorySecrets, SAMPLE_BYTES, downloadable_local_llm_descriptor, gated_helper_command,
};

pub const DICTATE_ID: &str = "dictate";
pub const TRANSLATE_ID: &str = "translate";
pub const CLOUD_ASR_ID: &str = "cloud-asr-stub";

struct SilentSession(InputLevel);

impl AudioCaptureSession for SilentSession {
    fn read_chunk(&mut self, wait: Duration) -> AppResult<Option<AudioChunk>> {
        thread::sleep(wait.min(Duration::from_millis(5)));
        Ok(None)
    }

    fn stop(&mut self) -> AppResult<AudioChunk> {
        Ok(AudioChunk::new(Vec::new(), 16_000, 1))
    }

    fn cancel(&mut self) -> AppResult<()> {
        Ok(())
    }

    fn is_active(&self) -> bool {
        true
    }

    fn interruption(&self) -> Option<AppError> {
        None
    }

    fn dropouts(&self) -> u32 {
        0
    }

    fn level(&self) -> InputLevel {
        self.0.clone()
    }
}

pub struct StubAudio;

impl AudioSource for StubAudio {
    fn list_devices(&self) -> AppResult<Vec<AudioDevice>> {
        Ok(Vec::new())
    }

    fn start_capture(
        &self,
        _config: AudioCaptureConfig,
    ) -> AppResult<Box<dyn AudioCaptureSession>> {
        Ok(Box::new(SilentSession(InputLevel::new())))
    }
}

pub struct StubInjector;

impl TextInjector for StubInjector {
    fn insert(&self, _text: &str, method: InsertMethod) -> AppResult<InsertOutcome> {
        Ok(InsertOutcome::success(method))
    }
}

#[derive(Default)]
pub struct DrivenHotkeys {
    listener: Mutex<Option<ShortcutListener>>,
    ready: Condvar,
}

impl DrivenHotkeys {
    pub fn tap(&self, id: &str, ts: &mut u64) {
        let mut guard = self.listener.lock().unwrap();
        while guard.is_none() {
            guard = self.ready.wait(guard).unwrap();
        }
        if let Some(listener) = guard.as_mut() {
            listener(HotkeyNotice::Shortcut(ShortcutEvent {
                binding_id: ShortcutId::new(id),
                state: ShortcutState::Pressed,
                timestamp_ms: *ts,
            }));
            listener(HotkeyNotice::Shortcut(ShortcutEvent {
                binding_id: ShortcutId::new(id),
                state: ShortcutState::Released,
                timestamp_ms: *ts + 1,
            }));
            *ts += 2;
        }
    }
}

impl HotkeySource for DrivenHotkeys {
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

    fn listen(&self, listener: ShortcutListener) -> AppResult<()> {
        *self.listener.lock().unwrap() = Some(listener);
        self.ready.notify_all();
        Ok(())
    }

    fn stop_listening(&self) -> AppResult<()> {
        *self.listener.lock().unwrap() = None;
        Ok(())
    }
}

pub fn cloud_asr_stub() -> ModelDescriptor {
    let model = ModelDescriptor {
        id: ModelId::new(CLOUD_ASR_ID),
        name: "Cloud Stub".to_owned(),
        kind: ModelKind::Asr,
        engine: ProviderId::new("cloud-stub"),
        group: None,
        license: None,
        capabilities: Vec::new(),
        recommended_for: Vec::new(),
        files: Vec::new(),
        provided_by_system: false,
        runs_in_cloud: true,
        named_paths: Vec::new(),
        engine_settings: vec![
            ("protocol".to_owned(), "token-stream-ws".to_owned()),
            ("endpoint".to_owned(), "wss://example.invalid/ws".to_owned()),
            ("secretKey".to_owned(), "cloud.stub.key".to_owned()),
            ("remoteModel".to_owned(), "stub-v1".to_owned()),
            ("audioFormat".to_owned(), "pcm_s16le".to_owned()),
            ("sampleRateHz".to_owned(), "16000".to_owned()),
            ("languageMixing".to_owned(), "mixed".to_owned()),
        ],
        supported_platforms: PlatformTarget::ALL.to_vec(),
        supported_languages: vec![Language::parse("en").unwrap()],
    };
    model.validate().unwrap();
    model
}

pub fn translate_setup(llm_model_id: Option<&str>) -> DictationSetup {
    let mut settings = UserSettings::new(Languages::parse("en").unwrap());
    settings.asr_model_id = Some(ModelId::new(CLOUD_ASR_ID));
    settings.recording_source = Some(RecordingSource::Microphone);
    settings.insert_method = Some(InsertMethod::CopyOnly);
    settings.output_timing = Some(OutputTiming::AtTheEnd);
    settings.hotkeys = vec![
        HotkeyBinding {
            id: ShortcutId::new(DICTATE_ID),
            modifiers: Vec::new(),
            key: Some(KeyCode::Function(1)),
            trigger_mode: HotkeyTriggerMode::ToggleOnPress,
            mode_id: None,
        },
        HotkeyBinding {
            id: ShortcutId::new(TRANSLATE_ID),
            modifiers: Vec::new(),
            key: Some(KeyCode::Function(2)),
            trigger_mode: HotkeyTriggerMode::ToggleOnPress,
            mode_id: Some(ModeId::new(TRANSLATE_ID)),
        },
    ];
    let mut translate_mode = Mode::with_llm(
        ModeId::new(TRANSLATE_ID),
        "Translate",
        "Translate to {target_language}",
    );
    translate_mode.target_language = Some(Language::parse("ja").unwrap());
    DictationSetup {
        settings,
        fillers: None,
        terms: Vec::new(),
        correction_prompt: None,
        correction_dictionary_template: None,
        modes: vec![ModeSetup {
            mode: translate_mode,
            dictionary_template: None,
            llm_model_id: llm_model_id.map(ModelId::new),
            required_capability: Some(LlmCapability::Translate),
        }],
        cloud_asrs: Vec::new(),
        custom_llms: Vec::new(),
        learning_enabled: false,
    }
}

pub fn make_runtime_deps(
    dir: &Path,
    local_llm_id: &str,
    started_path: &Path,
    release_path: &Path,
    hotkeys: Arc<DrivenHotkeys>,
) -> RuntimeDeps {
    let local_llm = downloadable_local_llm_descriptor(local_llm_id, PlatformTarget::ALL.to_vec());
    let catalog = ModelCatalog::new(vec![cloud_asr_stub(), local_llm]).unwrap();
    let secrets = Arc::new(MemorySecrets::default());
    secrets.set("cloud.stub.key", "sk-stub");
    let model_store = Arc::new(
        LocalModelStore::new(
            catalog.clone(),
            dir.join("store"),
            &ModelsConfig::bundled().unwrap().download,
            Vec::new(),
        )
        .unwrap()
        .with_secrets(Arc::clone(&secrets) as Arc<dyn SecretStore>),
    );
    let import_src = dir.join("weights");
    fs::create_dir_all(&import_src).unwrap();
    fs::write(import_src.join("weights.gguf"), SAMPLE_BYTES).unwrap();
    model_store
        .import_local(&ModelId::new(local_llm_id), &import_src)
        .unwrap();

    let helpers = BTreeMap::from([(
        ProviderId::new(local_facts::LLAMA_CPP_ENGINE_ID),
        gated_helper_command(started_path, release_path),
    )]);
    RuntimeDeps {
        audio: Arc::new(StubAudio),
        system_audio: None,
        injector: Arc::new(StubInjector),
        hotkeys: hotkeys as Arc<dyn HotkeySource>,
        models: model_store as Arc<dyn ModelStore>,
        secrets: Some(secrets as Arc<dyn SecretStore>),
        catalog,
        workers: BTreeMap::new(),
        llm_helpers: helpers,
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
    }
}
