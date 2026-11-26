use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use asr_cloud::CloudAsrConfig;
use asr_local::{BackendSpec, ModelBackend, RecognitionTuning, SpeechModel};
use audio::AudioConfig;
use dictation_api::{HotkeySource, ModelStore, TextInjector};
use dictation_types::{
    AppError, AppResult, AsrOptions, CancelToken, DownloadProgress, ErrorKind, HotkeyBinding,
    HotkeyTriggerMode, InsertMethod, KeyCode, Language, Languages, ModelDescriptor, ModelId,
    ModelInstallState, ModelKind, ModelStatus, OutputTiming, PlatformTarget, ProviderId,
    RecordingSource, ShortcutId, ShortcutState, UserSettings,
};
use llm_cloud::CloudLlmConfig;
use llm_local::LlmLocalConfig;
use model_store::ModelCatalog;
use pipeline::{PipelineConfig, PipelineEvent};

use super::super::llm_tests::fakes::{
    ASR_ENGINE_ID, DICTATE_SHORTCUT_ID, DrivenHotkeys, FixedAudio, PassThroughSplitter,
    RecordingInjector,
};
use super::super::{DictationRuntime, DictationSetup, RuntimeEvent, TestOverrides};
use crate::{RuntimeConfig, RuntimeDeps};

#[path = "request_tests/hotwords.rs"]
mod hotwords;
#[path = "request_tests/language_filtering.rs"]
mod language_filtering;

const EVENT_WAIT: Duration = Duration::from_secs(4);

struct StaticModel {
    reply: String,
    seen: Arc<Mutex<Vec<AsrOptions>>>,
}

impl SpeechModel for StaticModel {
    fn recognise(
        &self,
        _samples: &[f32],
        _sample_rate_hz: u32,
        opts: &AsrOptions,
        _cancel: &CancelToken,
    ) -> AppResult<String> {
        self.seen.lock().unwrap().push(opts.clone());
        Ok(self.reply.clone())
    }
}

struct StaticBackend {
    reply: String,
    seen: Arc<Mutex<Vec<AsrOptions>>>,
}

impl StaticBackend {
    fn new(reply: impl Into<String>, seen: Arc<Mutex<Vec<AsrOptions>>>) -> Self {
        Self {
            reply: reply.into(),
            seen,
        }
    }
}

impl BackendSpec for StaticBackend {
    fn engine_id(&self) -> ProviderId {
        ProviderId::new(ASR_ENGINE_ID)
    }

    fn check(&self, _model: &ModelDescriptor) -> AppResult<()> {
        Ok(())
    }
}

impl ModelBackend for StaticBackend {
    fn load(
        &self,
        _model: &ModelDescriptor,
        _dir: &Path,
        _tuning: &RecognitionTuning,
        _cancel: &CancelToken,
    ) -> AppResult<Box<dyn SpeechModel>> {
        Ok(Box::new(StaticModel {
            reply: self.reply.clone(),
            seen: Arc::clone(&self.seen),
        }))
    }
}

struct ReadyStore(ModelCatalog);

impl ReadyStore {
    fn ready(descriptor: ModelDescriptor) -> ModelStatus {
        ModelStatus {
            descriptor,
            state: ModelInstallState::Installed {
                local_path: String::new(),
                loaded_in_memory: false,
            },
        }
    }
}

impl ModelStore for ReadyStore {
    fn list_catalog(&self) -> AppResult<Vec<ModelDescriptor>> {
        Ok(self.0.entries().to_vec())
    }
    fn list_statuses(&self) -> AppResult<Vec<ModelStatus>> {
        Ok(self.0.entries().iter().cloned().map(Self::ready).collect())
    }
    fn get_status(&self, id: &ModelId) -> AppResult<Option<ModelStatus>> {
        Ok(self.0.get(id).cloned().map(Self::ready))
    }
    fn install(
        &self,
        _id: &ModelId,
        _progress: &dyn Fn(&DownloadProgress),
        _cancel: &CancelToken,
    ) -> AppResult<ModelStatus> {
        Err(AppError::unsupported("unused"))
    }
    fn delete(&self, _id: &ModelId) -> AppResult<bool> {
        Ok(false)
    }
    fn discard_partial(&self, _id: &ModelId) -> AppResult<bool> {
        Ok(false)
    }
    fn import_local(&self, _id: &ModelId, _from: &Path) -> AppResult<ModelStatus> {
        Err(AppError::unsupported("unused"))
    }
    fn local_path(&self, id: &ModelId) -> AppResult<Option<PathBuf>> {
        Ok(self.0.get(id).map(|_| PathBuf::new()))
    }
    fn mark_loaded(&self, _id: &ModelId, _loaded: bool) -> AppResult<()> {
        Ok(())
    }
}

fn setup_for(model_id: &str, languages: &str) -> DictationSetup {
    let mut settings = UserSettings::new(Languages::parse(languages).unwrap());
    settings.asr_model_id = Some(ModelId::new(model_id));
    settings.recording_source = Some(RecordingSource::Microphone);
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

#[test]
fn locale_mapped_single_language_model_rejects_multiple_variants_before_recording() {
    let model = ModelDescriptor {
        id: ModelId::new("sys-locale-mapped"),
        name: "Locale Mapped".to_owned(),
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
            ("locale.zh-CN".to_owned(), "zh_CN".to_owned()),
            ("locale.zh-Hans".to_owned(), "zh_CN".to_owned()),
            ("locale.zh-TW".to_owned(), "zh_TW".to_owned()),
            ("locale.de-DE".to_owned(), "de_DE".to_owned()),
            ("locale.de-AT".to_owned(), "de_AT".to_owned()),
        ],
        supported_platforms: PlatformTarget::ALL.to_vec(),
        supported_languages: ["zh-CN", "zh-TW", "de-DE", "de-AT"]
            .iter()
            .map(|code| Language::parse(code).unwrap())
            .collect(),
    };
    let catalog = ModelCatalog::new(vec![model]).unwrap();
    let hotkeys = DrivenHotkeys::new();
    let injector = RecordingInjector::new();
    let (tx, rx) = channel();
    let runtime = DictationRuntime::start_with_overrides(
        RuntimeDeps {
            audio: Arc::new(FixedAudio),
            system_audio: None,
            injector: Arc::clone(&injector) as Arc<dyn TextInjector>,
            hotkeys: Arc::clone(&hotkeys) as Arc<dyn HotkeySource>,
            models: Arc::new(ReadyStore(catalog.clone())),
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
            backends: Some(vec![Arc::new(StaticBackend::new(
                "Recognised",
                Arc::new(Mutex::new(Vec::new())),
            ))]),
            splitter: Some(Arc::new(PassThroughSplitter)),
            ..TestOverrides::default()
        },
        Arc::new(move |event| {
            let _ = tx.send(event.clone());
        }),
    );

    let mut ts = 1;
    let mut tap = || {
        hotkeys.press(ShortcutState::Pressed, ts);
        hotkeys.press(ShortcutState::Released, ts + 1);
        ts += 2;
    };

    runtime.configure(setup_for("sys-locale-mapped", "zh-CN+zh-TW"));
    loop {
        if matches!(
            rx.recv_timeout(EVENT_WAIT).unwrap(),
            RuntimeEvent::ModelLoaded(_)
        ) {
            break;
        }
    }

    for pair in ["zh-CN+zh-TW", "de-DE+de-AT"] {
        runtime.configure(setup_for("sys-locale-mapped", pair));
        tap();
        let err = loop {
            match rx.recv_timeout(EVENT_WAIT).unwrap() {
                RuntimeEvent::StartFailed(error) => break error,
                RuntimeEvent::Listening(_) => panic!("{pair} must not start recording"),
                _ => {}
            }
        };
        assert_eq!(err.kind, ErrorKind::UnsupportedLanguageVariants, "{pair}");
    }

    runtime.configure(setup_for("sys-locale-mapped", "zh-CN+zh-Hans"));
    tap();
    loop {
        match rx.recv_timeout(EVENT_WAIT).unwrap() {
            RuntimeEvent::Listening(_) => break,
            RuntimeEvent::StartFailed(err) | RuntimeEvent::Failed(err) => {
                panic!("unexpected failure: {err}")
            }
            _ => {}
        }
    }
    tap();
    loop {
        match rx.recv_timeout(EVENT_WAIT).unwrap() {
            RuntimeEvent::Dictation(PipelineEvent::Completed { .. }) => break,
            RuntimeEvent::Failed(err) => panic!("unexpected failure: {err}"),
            _ => {}
        }
    }
    assert_eq!(injector.take(), ["Recognised"]);
}

#[test]
fn first_only_locale_mapped_model_accepts_multiple_languages_and_variants() {
    let model = ModelDescriptor {
        id: ModelId::new("sys-first-only"),
        name: "First-only locale-mapped system model".to_owned(),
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
            ("languageMixing".to_owned(), "first-only".to_owned()),
            ("supportsHotwords".to_owned(), "false".to_owned()),
            ("locale.zh-CN".to_owned(), "zh_CN".to_owned()),
            ("locale.zh-TW".to_owned(), "zh_TW".to_owned()),
            ("locale.en-US".to_owned(), "en_US".to_owned()),
            ("locale.de-DE".to_owned(), "de_DE".to_owned()),
        ],
        supported_platforms: PlatformTarget::ALL.to_vec(),
        supported_languages: vec![
            Language::parse("zh-CN").unwrap(),
            Language::parse("zh-TW").unwrap(),
            Language::parse("en-US").unwrap(),
            Language::parse("de-DE").unwrap(),
        ],
    };
    let catalog = ModelCatalog::new(vec![model]).unwrap();
    let hotkeys = DrivenHotkeys::new();
    let injector = RecordingInjector::new();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (tx, rx) = channel();
    let runtime = DictationRuntime::start_with_overrides(
        RuntimeDeps {
            audio: Arc::new(FixedAudio),
            system_audio: None,
            injector: Arc::clone(&injector) as Arc<dyn TextInjector>,
            hotkeys: Arc::clone(&hotkeys) as Arc<dyn HotkeySource>,
            models: Arc::new(ReadyStore(catalog.clone())),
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
            backends: Some(vec![Arc::new(StaticBackend::new(
                "Recognised",
                Arc::clone(&seen),
            ))]),
            splitter: Some(Arc::new(PassThroughSplitter)),
            ..TestOverrides::default()
        },
        Arc::new(move |event| {
            let _ = tx.send(event.clone());
        }),
    );

    let mut ts = 1;
    let mut tap = || {
        hotkeys.press(ShortcutState::Pressed, ts);
        hotkeys.press(ShortcutState::Released, ts + 1);
        ts += 2;
    };

    runtime.configure(setup_for("sys-first-only", "zh-CN+en-US"));
    loop {
        if matches!(
            rx.recv_timeout(EVENT_WAIT).unwrap(),
            RuntimeEvent::ModelLoaded(_)
        ) {
            break;
        }
    }

    for combo in ["zh-CN+en-US", "zh-CN+zh-TW", "zh-CN+en-US+de-DE"] {
        runtime.configure(setup_for("sys-first-only", combo));
        tap();
        loop {
            match rx.recv_timeout(EVENT_WAIT).unwrap() {
                RuntimeEvent::Listening(_) => break,
                RuntimeEvent::StartFailed(err) | RuntimeEvent::Failed(err) => {
                    panic!("{combo} must start listening: {err}")
                }
                _ => {}
            }
        }
        tap();
        loop {
            match rx.recv_timeout(EVENT_WAIT).unwrap() {
                RuntimeEvent::Dictation(PipelineEvent::Completed { .. }) => break,
                RuntimeEvent::Failed(err) => panic!("{combo} must complete: {err}"),
                _ => {}
            }
        }
        assert_eq!(injector.take(), ["Recognised"]);
    }

    let seen_codes: Vec<String> = seen
        .lock()
        .unwrap()
        .iter()
        .map(|opts| opts.languages.code())
        .collect();
    assert_eq!(
        seen_codes,
        vec!["zh-CN+en-US", "zh-CN+zh-TW", "zh-CN+en-US+de-DE"]
    );
}
