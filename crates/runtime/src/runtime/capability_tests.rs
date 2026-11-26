use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use asr_cloud::CloudAsrConfig;
use asr_local::{BackendSpec, ModelBackend, RecognitionTuning, SpeechModel};
use audio::AudioConfig;
use dictation_api::{HotkeySource, ModelStore, TextInjector};
use dictation_types::{
    AppError, AppResult, AsrOptions, CancelToken, DownloadProgress, ErrorKind, HotkeyBinding,
    HotkeyTriggerMode, InsertMethod, KeyCode, Language, Languages, ModelDescriptor, ModelFile,
    ModelId, ModelInstallState, ModelKind, ModelStatus, OutputTiming, PlatformTarget, ProviderId,
    RecordingSource, ShortcutId, ShortcutState, Term, TermId, TermKind, UserSettings,
};
use llm_cloud::CloudLlmConfig;
use llm_local::LlmLocalConfig;
use model_store::ModelCatalog;
use pipeline::{PipelineConfig, PipelineEvent};

use super::llm_tests::fakes::{
    ASR_ENGINE_ID, DICTATE_SHORTCUT_ID, DrivenHotkeys, FixedAudio, PassThroughSplitter,
    RecordingInjector,
};
use super::{DictationRuntime, DictationSetup, RuntimeEvent, TestOverrides};
use crate::{RuntimeConfig, RuntimeDeps};

const NO_HOTWORDS_MODEL: &str = "asr-no-hotwords";
const WITH_HOTWORDS_MODEL: &str = "asr-with-hotwords";
const LIMITED_MIXING_MODEL: &str = "asr-limited-mixing";
const LOCAL_MODEL: &str = "asr-local-file";

struct RecordingSpeechModel {
    text: String,
    seen: Arc<Mutex<Vec<AsrOptions>>>,
    fail: Arc<Mutex<Option<AppError>>>,
}

impl SpeechModel for RecordingSpeechModel {
    fn recognise(
        &self,
        _samples: &[f32],
        _sample_rate_hz: u32,
        opts: &AsrOptions,
        _cancel: &CancelToken,
    ) -> AppResult<String> {
        self.seen.lock().unwrap().push(opts.clone());
        if let Some(error) = self.fail.lock().unwrap().clone() {
            return Err(error);
        }
        Ok(self.text.clone())
    }
}

struct RecordingBackend {
    text: String,
    seen: Arc<Mutex<Vec<AsrOptions>>>,
    load_fail: Arc<Mutex<Option<AppError>>>,
    recognise_fail: Arc<Mutex<Option<AppError>>>,
}

impl BackendSpec for RecordingBackend {
    fn engine_id(&self) -> ProviderId {
        ProviderId::new(ASR_ENGINE_ID)
    }

    fn check(&self, _model: &ModelDescriptor) -> AppResult<()> {
        Ok(())
    }
}

impl ModelBackend for RecordingBackend {
    fn load(
        &self,
        _model: &ModelDescriptor,
        _dir: &Path,
        _tuning: &RecognitionTuning,
        _cancel: &CancelToken,
    ) -> AppResult<Box<dyn SpeechModel>> {
        if let Some(error) = self.load_fail.lock().unwrap().clone() {
            return Err(error);
        }
        Ok(Box::new(RecordingSpeechModel {
            text: self.text.clone(),
            seen: Arc::clone(&self.seen),
            fail: Arc::clone(&self.recognise_fail),
        }))
    }
}

struct InstalledCatalogStore {
    catalog: ModelCatalog,
}

impl InstalledCatalogStore {
    fn installed(descriptor: ModelDescriptor) -> ModelStatus {
        ModelStatus {
            descriptor,
            state: ModelInstallState::Installed {
                local_path: String::new(),
                loaded_in_memory: false,
            },
        }
    }
}

impl ModelStore for InstalledCatalogStore {
    fn list_catalog(&self) -> AppResult<Vec<ModelDescriptor>> {
        Ok(self.catalog.entries().to_vec())
    }

    fn list_statuses(&self) -> AppResult<Vec<ModelStatus>> {
        Ok(self
            .catalog
            .entries()
            .iter()
            .cloned()
            .map(Self::installed)
            .collect())
    }

    fn get_status(&self, id: &ModelId) -> AppResult<Option<ModelStatus>> {
        Ok(self.catalog.get(id).cloned().map(Self::installed))
    }

    fn install(
        &self,
        _id: &ModelId,
        _progress: &dyn Fn(&DownloadProgress),
        _cancel: &CancelToken,
    ) -> AppResult<ModelStatus> {
        Err(AppError::unsupported("install not used in this test"))
    }

    fn delete(&self, _id: &ModelId) -> AppResult<bool> {
        Ok(false)
    }

    fn discard_partial(&self, _id: &ModelId) -> AppResult<bool> {
        Ok(false)
    }

    fn import_local(&self, _id: &ModelId, _from: &Path) -> AppResult<ModelStatus> {
        Err(AppError::unsupported("import not used in this test"))
    }

    fn local_path(&self, id: &ModelId) -> AppResult<Option<PathBuf>> {
        Ok(self.catalog.get(id).map(|_| PathBuf::from("installed")))
    }

    fn mark_loaded(&self, _id: &ModelId, _loaded: bool) -> AppResult<()> {
        Ok(())
    }
}

fn model_entry(
    id: &str,
    provided_by_system: bool,
    languages: &[&str],
    settings: &[(&str, &str)],
) -> ModelDescriptor {
    let files = if provided_by_system {
        Vec::new()
    } else {
        vec![ModelFile {
            path: "weights.bin".to_owned(),
            size_bytes: 1,
            sha256: "0000000000000000000000000000000000000000000000000000000000000000".to_owned(),
            download_urls: vec!["https://example.invalid/weights.bin".to_owned()],
            unpack: None,
        }]
    };
    let mut engine_settings = vec![("sampleRateHz".to_owned(), "16000".to_owned())];
    engine_settings.extend(
        settings
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned())),
    );
    let descriptor = ModelDescriptor {
        id: ModelId::new(id),
        name: id.to_owned(),
        kind: ModelKind::Asr,
        engine: ProviderId::new(ASR_ENGINE_ID),
        group: None,
        license: None,
        capabilities: Vec::new(),
        recommended_for: Vec::new(),
        files,
        provided_by_system,
        runs_in_cloud: false,
        named_paths: Vec::new(),
        engine_settings,
        supported_platforms: PlatformTarget::ALL.to_vec(),
        supported_languages: languages
            .iter()
            .map(|code| Language::parse(code).unwrap())
            .collect(),
    };
    descriptor.validate().unwrap();
    descriptor
}

fn test_catalog() -> ModelCatalog {
    ModelCatalog::new(vec![
        model_entry(
            NO_HOTWORDS_MODEL,
            true,
            &["pt", "ko"],
            &[("languageMixing", "one"), ("supportsHotwords", "false")],
        ),
        model_entry(
            WITH_HOTWORDS_MODEL,
            true,
            &["pt", "ko"],
            &[("languageMixing", "mixed"), ("supportsHotwords", "true")],
        ),
        model_entry(
            LIMITED_MIXING_MODEL,
            true,
            &["pt", "ko", "fi"],
            &[
                ("languageMixing", "mixed"),
                ("maxMixedLanguages", "2"),
                ("supportsHotwords", "false"),
            ],
        ),
        model_entry(
            LOCAL_MODEL,
            false,
            &["pt", "ko"],
            &[("languageMixing", "mixed"), ("supportsHotwords", "false")],
        ),
    ])
    .unwrap()
}

fn setup(model_id: &str, languages: &str, terms: Vec<Term>) -> DictationSetup {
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
        terms,
        correction_prompt: None,
        correction_dictionary_template: None,
        modes: Vec::new(),
        cloud_asrs: Vec::new(),
        custom_llms: Vec::new(),
        learning_enabled: false,
    }
}

fn sample_terms() -> Vec<Term> {
    vec![
        Term::new(
            TermId::new("0"),
            "Reykjavik",
            TermKind::default(),
            Language::parse("pt").unwrap(),
        )
        .unwrap()
        .with_aliases(["recognised"]),
    ]
}

fn wait_for<T>(rx: &Receiver<RuntimeEvent>, mut pick: impl FnMut(RuntimeEvent) -> Option<T>) -> T {
    let wait = Duration::from_secs(4);
    loop {
        let event = rx
            .recv_timeout(wait)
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

struct Harness {
    runtime: DictationRuntime,
    hotkeys: Arc<DrivenHotkeys>,
    injector: Arc<RecordingInjector>,
    seen: Arc<Mutex<Vec<AsrOptions>>>,
    load_fail: Arc<Mutex<Option<AppError>>>,
    recognise_fail: Arc<Mutex<Option<AppError>>>,
    rx: Receiver<RuntimeEvent>,
}

fn start_harness() -> Harness {
    let catalog = test_catalog();
    let models: Arc<dyn ModelStore> = Arc::new(InstalledCatalogStore {
        catalog: catalog.clone(),
    });
    let hotkeys = DrivenHotkeys::new();
    let injector = RecordingInjector::new();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let load_fail = Arc::new(Mutex::new(None));
    let recognise_fail = Arc::new(Mutex::new(None));
    let backend: Arc<dyn ModelBackend> = Arc::new(RecordingBackend {
        text: "Recognised speech".to_owned(),
        seen: Arc::clone(&seen),
        load_fail: Arc::clone(&load_fail),
        recognise_fail: Arc::clone(&recognise_fail),
    });
    let deps = RuntimeDeps {
        audio: Arc::new(FixedAudio),
        system_audio: None,
        injector: Arc::clone(&injector) as Arc<dyn TextInjector>,
        hotkeys: Arc::clone(&hotkeys) as Arc<dyn HotkeySource>,
        models,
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
            backends: Some(vec![backend]),
            splitter: Some(Arc::new(PassThroughSplitter)),
            ..TestOverrides::default()
        },
        Arc::new(move |event| drop(tx.send(event.clone()))),
    );
    Harness {
        runtime,
        hotkeys,
        injector,
        seen,
        load_fail,
        recognise_fail,
        rx,
    }
}

fn finish_dictation(harness: &Harness, ts: &mut u64) {
    tap(&harness.hotkeys, *ts);
    *ts += 2;
    wait_for(&harness.rx, |event| match event {
        RuntimeEvent::Listening(_) => Some(()),
        RuntimeEvent::Failed(error) => panic!("unexpected runtime failure: {error}"),
        _ => None,
    });
    tap(&harness.hotkeys, *ts);
    *ts += 2;
    wait_for(&harness.rx, |event| match event {
        RuntimeEvent::Dictation(PipelineEvent::Completed { .. }) => Some(()),
        RuntimeEvent::Dictation(PipelineEvent::Failed { error, .. }) => {
            panic!("unexpected pipeline failure: {error}")
        }
        RuntimeEvent::Failed(error) => panic!("unexpected runtime failure: {error}"),
        _ => None,
    });
}

fn wait_loaded(harness: &Harness) {
    wait_for(&harness.rx, |event| {
        matches!(event, RuntimeEvent::ModelLoaded(_)).then_some(())
    });
}

fn trigger_failure(harness: &Harness, ts: &mut u64) -> AppError {
    tap(&harness.hotkeys, *ts);
    *ts += 2;
    wait_for(&harness.rx, |event| match event {
        RuntimeEvent::StartFailed(error) => Some(error),
        RuntimeEvent::Listening(_) => panic!("should not start recording for rejected languages"),
        _ => None,
    })
}

fn run_expecting_pipeline_failure(harness: &Harness, ts: &mut u64) -> AppError {
    tap(&harness.hotkeys, *ts);
    *ts += 2;
    wait_for(&harness.rx, |event| {
        matches!(event, RuntimeEvent::Listening(_)).then_some(())
    });
    tap(&harness.hotkeys, *ts);
    *ts += 2;
    wait_for(&harness.rx, |event| match event {
        RuntimeEvent::Dictation(PipelineEvent::Failed { error, .. }) => Some(error),
        _ => None,
    })
}

#[test]
fn hotwords_are_omitted_when_model_lacks_support_and_kept_when_supported() {
    let harness = start_harness();
    let mut ts = 1;

    harness
        .runtime
        .configure(setup(NO_HOTWORDS_MODEL, "pt", sample_terms()));
    wait_loaded(&harness);
    finish_dictation(&harness, &mut ts);
    assert_eq!(harness.injector.take(), ["Reykjavik speech"]);
    assert!(harness.seen.lock().unwrap()[0].hotwords.is_empty());

    harness
        .runtime
        .configure(setup(WITH_HOTWORDS_MODEL, "pt", sample_terms()));
    wait_loaded(&harness);
    finish_dictation(&harness, &mut ts);
    assert_eq!(harness.injector.take(), ["Reykjavik speech"]);
    let seen = harness.seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[1].hotwords.len(), 1);
    assert_eq!(seen[1].hotwords[0].canonical, "Reykjavik");
}

#[test]
fn unsupported_language_and_combination_fail_with_specific_error_kinds_before_recording() {
    let harness = start_harness();
    let mut ts = 1;

    harness
        .runtime
        .configure(setup(NO_HOTWORDS_MODEL, "fi", Vec::new()));
    wait_loaded(&harness);
    let err = trigger_failure(&harness, &mut ts);
    assert_eq!(err.kind, ErrorKind::UnsupportedLanguage, "{err}");
    assert!(harness.seen.lock().unwrap().is_empty());

    harness
        .runtime
        .configure(setup(NO_HOTWORDS_MODEL, "pt+ko", Vec::new()));
    let err = trigger_failure(&harness, &mut ts);
    assert_eq!(err.kind, ErrorKind::UnsupportedLanguageCombination, "{err}");
    assert!(harness.seen.lock().unwrap().is_empty());

    harness
        .runtime
        .configure(setup(LIMITED_MIXING_MODEL, "pt+ko+fi", Vec::new()));
    wait_loaded(&harness);
    let err = trigger_failure(&harness, &mut ts);
    assert_eq!(err.kind, ErrorKind::UnsupportedLanguageCombination, "{err}");

    harness
        .runtime
        .configure(setup(LIMITED_MIXING_MODEL, "pt+ko", Vec::new()));
    finish_dictation(&harness, &mut ts);
    assert_eq!(harness.injector.take(), ["Recognised speech"]);
}

#[test]
fn system_speech_asset_missing_passes_through_without_remapping_model_store_errors() {
    let harness = start_harness();
    let mut ts = 1;
    let missing = AppError::system_speech_asset_missing("missing");
    let store = AppError::model("store failure");

    for (model, fail) in [
        (NO_HOTWORDS_MODEL, missing.clone()),
        (WITH_HOTWORDS_MODEL, store.clone()),
    ] {
        let expected = fail.kind.clone();
        *harness.load_fail.lock().unwrap() = Some(fail);
        harness.runtime.configure(setup(model, "pt", Vec::new()));
        let err = wait_for(&harness.rx, |e| match e {
            RuntimeEvent::Failed(error) => Some(error),
            _ => None,
        });
        assert_eq!(err.kind, expected, "{err}");
    }
    *harness.load_fail.lock().unwrap() = None;

    for (model, fail) in [
        (NO_HOTWORDS_MODEL, missing),
        (WITH_HOTWORDS_MODEL, store.clone()),
        (LOCAL_MODEL, store),
    ] {
        let expected = fail.kind.clone();
        harness.runtime.configure(setup(model, "pt", Vec::new()));
        wait_loaded(&harness);
        *harness.recognise_fail.lock().unwrap() = Some(fail);
        let err = run_expecting_pipeline_failure(&harness, &mut ts);
        assert_eq!(err.kind, expected, "{err}");
    }
}
