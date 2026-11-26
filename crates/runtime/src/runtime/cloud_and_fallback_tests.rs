mod fakes;
mod fallback_order;

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use asr_cloud::{CloudAsrConfig, capabilities_of as cloud_capabilities_of};
use asr_local::{ModelBackend, RecognitionTuning};
use audio::AudioConfig;
use dictation_api::{Clock, HotkeySource, ModelStore, SecretStore, TextInjector};
use dictation_types::{
    AppError, ErrorKind, HotkeyBinding, HotkeyTriggerMode, InsertMethod, KeyCode, Language,
    Languages, ModelDescriptor, ModelFile, ModelId, ModelKind, OutputTiming, PlatformTarget,
    ProviderId, RecordingSource, ShortcutId, ShortcutState, Term, TermId, TermKind, UserSettings,
};
use fakes::{CloudReply, FakeCloudEngine, FakeSecretStore, LocalReply, ScriptedLocalBackend};
use llm_cloud::CloudLlmConfig;
use llm_local::LlmLocalConfig;
use model_store::{LocalModelStore, ModelCatalog, ModelsConfig};
use pipeline::{PipelineConfig, PipelineEvent};

use super::llm_tests::fakes::{
    ASR_ENGINE_ID, DICTATE_SHORTCUT_ID, DrivenHotkeys, FixedAudio, PassThroughSplitter,
    RecordingInjector, StubBackend, TempDir,
};
use super::{CloudEngineFactory, DictationRuntime, DictationSetup, RuntimeEvent, TestOverrides};
use crate::{AsrFallbackConfig, RuntimeConfig, RuntimeDeps};

const CLOUD_A_ID: &str = "cloud-model-a";
const CLOUD_B_ID: &str = "cloud-model-b";
const LOCAL_BACKUP_ID: &str = "local-backup";
const LOCAL_06B_ID: &str = "qwen3-asr-0.6b-int8";
const LOCAL_17B_ID: &str = "qwen3-asr-1.7b-q8-0";
const UNINSTALLED_LOCAL_ID: &str = "local-uninstalled";

struct ManualClock {
    monotonic: AtomicU64,
}

impl ManualClock {
    fn new(start_ms: u64) -> Self {
        Self {
            monotonic: AtomicU64::new(start_ms),
        }
    }

    fn advance(&self, delta_ms: u64) {
        self.monotonic.fetch_add(delta_ms, Ordering::SeqCst);
    }
}

impl Clock for ManualClock {
    fn now_ms(&self) -> u64 {
        self.monotonic.load(Ordering::SeqCst)
    }

    fn monotonic_ms(&self) -> u64 {
        self.monotonic.load(Ordering::SeqCst)
    }
}

fn ready_local_descriptor(id: &str, engine: &str) -> ModelDescriptor {
    let model = ModelDescriptor {
        id: ModelId::new(id),
        name: id.to_owned(),
        kind: ModelKind::Asr,
        engine: ProviderId::new(engine),
        group: None,
        license: None,
        capabilities: Vec::new(),
        recommended_for: Vec::new(),
        files: vec![ModelFile {
            path: "weights.bin".to_owned(),
            size_bytes: 12,
            sha256: "510393854d64960ba88ce6570a152549c0b25837f9d9065d93121271c66014cb".to_owned(),
            download_urls: vec![format!("https://example.invalid/{id}/weights.bin")],
            unpack: None,
        }],
        provided_by_system: false,
        runs_in_cloud: false,
        named_paths: Vec::new(),
        engine_settings: vec![
            ("sampleRateHz".to_owned(), "16000".to_owned()),
            ("languageMixing".to_owned(), "mixed".to_owned()),
            ("supportsHotwords".to_owned(), "false".to_owned()),
        ],
        supported_platforms: PlatformTarget::ALL.to_vec(),
        supported_languages: vec![Language::parse("en").unwrap()],
    };
    model.validate().unwrap();
    model
}

fn cloud_descriptor(id: &str, engine: &str, secret_key: &str) -> ModelDescriptor {
    let model = ModelDescriptor {
        id: ModelId::new(id),
        name: id.to_owned(),
        kind: ModelKind::Asr,
        engine: ProviderId::new(engine),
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
            ("secretKey".to_owned(), secret_key.to_owned()),
            ("remoteModel".to_owned(), format!("remote-{id}")),
            ("audioFormat".to_owned(), "pcm_s16le".to_owned()),
            ("sampleRateHz".to_owned(), "16000".to_owned()),
            ("languageMixing".to_owned(), "mixed".to_owned()),
            ("supportsHotwords".to_owned(), "true".to_owned()),
        ],
        supported_platforms: PlatformTarget::ALL.to_vec(),
        supported_languages: vec![Language::parse("en").unwrap()],
    };
    model.validate().unwrap();
    model
}

fn local_backup_descriptor() -> ModelDescriptor {
    let model = ModelDescriptor {
        id: ModelId::new(LOCAL_BACKUP_ID),
        name: "Local Backup".to_owned(),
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
            ("supportsHotwords".to_owned(), "false".to_owned()),
        ],
        supported_platforms: PlatformTarget::ALL.to_vec(),
        supported_languages: vec![Language::parse("en").unwrap()],
    };
    model.validate().unwrap();
    model
}

fn uninstalled_local_descriptor() -> ModelDescriptor {
    let model = ModelDescriptor {
        id: ModelId::new(UNINSTALLED_LOCAL_ID),
        name: "Uninstalled Local".to_owned(),
        kind: ModelKind::Asr,
        engine: ProviderId::new(ASR_ENGINE_ID),
        group: None,
        license: None,
        capabilities: Vec::new(),
        recommended_for: Vec::new(),
        files: vec![ModelFile {
            path: "weights.bin".to_owned(),
            size_bytes: 16,
            sha256: "ab".repeat(32),
            download_urls: vec!["https://example.invalid/weights.bin".to_owned()],
            unpack: None,
        }],
        provided_by_system: false,
        runs_in_cloud: false,
        named_paths: Vec::new(),
        engine_settings: vec![
            ("sampleRateHz".to_owned(), "16000".to_owned()),
            ("languageMixing".to_owned(), "one".to_owned()),
        ],
        supported_platforms: PlatformTarget::ALL.to_vec(),
        supported_languages: vec![Language::parse("en").unwrap()],
    };
    model.validate().unwrap();
    model
}

fn make_setup_with_clouds(
    primary: &str,
    fallbacks: &[&str],
    with_hotword: bool,
    cloud_asrs: Vec<ModelDescriptor>,
) -> DictationSetup {
    let mut settings = UserSettings::new(Languages::parse("en").unwrap());
    settings.asr_model_id = Some(ModelId::new(primary));
    settings.asr_fallback_model_ids = fallbacks.iter().map(|id| ModelId::new(*id)).collect();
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
    let terms = with_hotword
        .then(|| {
            Term::new(
                TermId::new("term-1"),
                "VoiceDeck",
                TermKind::ProperNoun,
                Language::parse("en").unwrap(),
            )
            .unwrap()
        })
        .into_iter()
        .collect();
    DictationSetup {
        settings,
        fillers: None,
        terms,
        correction_prompt: None,
        correction_dictionary_template: None,
        modes: Vec::new(),
        cloud_asrs,
        custom_llms: Vec::new(),
        learning_enabled: false,
    }
}

fn make_setup_with_cloud(
    primary: &str,
    fallbacks: &[&str],
    with_hotword: bool,
    cloud_asr: Option<ModelDescriptor>,
) -> DictationSetup {
    make_setup_with_clouds(
        primary,
        fallbacks,
        with_hotword,
        cloud_asr.into_iter().collect(),
    )
}

fn make_setup(primary: &str, fallbacks: &[&str], with_hotword: bool) -> DictationSetup {
    make_setup_with_cloud(primary, fallbacks, with_hotword, None)
}

const EVENT_WAIT: Duration = Duration::from_secs(4);

fn wait_for<T>(rx: &Receiver<RuntimeEvent>, mut pick: impl FnMut(RuntimeEvent) -> Option<T>) -> T {
    loop {
        let event = rx
            .recv_timeout(EVENT_WAIT)
            .expect("timed out waiting for event");
        if let Some(found) = pick(event) {
            return found;
        }
    }
}

fn wait_failed(rx: &Receiver<RuntimeEvent>) -> AppError {
    wait_for(rx, |event| match event {
        RuntimeEvent::Failed(error) => Some(error),
        RuntimeEvent::ModelMissing => panic!("unexpected ModelMissing event"),
        _ => None,
    })
}

fn wait_start_failed(rx: &Receiver<RuntimeEvent>) -> AppError {
    wait_for(rx, |event| match event {
        RuntimeEvent::StartFailed(error) => Some(error),
        RuntimeEvent::ModelMissing => panic!("unexpected ModelMissing event"),
        _ => None,
    })
}

fn tap(hotkeys: &DrivenHotkeys, ts: &mut u64) {
    hotkeys.press(ShortcutState::Pressed, *ts);
    hotkeys.press(ShortcutState::Released, *ts + 1);
    *ts += 2;
}

fn complete_dictation(hotkeys: &DrivenHotkeys, rx: &Receiver<RuntimeEvent>, ts: &mut u64) {
    tap(hotkeys, ts);
    wait_for(rx, |event| match event {
        RuntimeEvent::Listening(_) => Some(()),
        RuntimeEvent::Failed(error) => panic!("unexpected runtime failure: {error}"),
        _ => None,
    });
    tap(hotkeys, ts);
    wait_for(rx, |event| match event {
        RuntimeEvent::Dictation(PipelineEvent::Completed { .. }) => Some(()),
        RuntimeEvent::Dictation(PipelineEvent::Failed { error, .. }) => {
            panic!("unexpected pipeline failure: {error}")
        }
        RuntimeEvent::Failed(error) => panic!("unexpected runtime failure: {error}"),
        _ => None,
    });
}

struct CloudHarness {
    _dir: TempDir,
    runtime: DictationRuntime,
    hotkeys: Arc<DrivenHotkeys>,
    injector: Arc<RecordingInjector>,
    secrets: Arc<FakeSecretStore>,
    replies: Arc<Mutex<HashMap<String, CloudReply>>>,
    cloud_calls: Arc<Mutex<Vec<String>>>,
    created_rx: Receiver<String>,
    rx: Receiver<RuntimeEvent>,
}

fn wait_created(rx: &Receiver<String>, expected: &[&str]) {
    let got: Vec<String> = expected
        .iter()
        .map(|_| rx.recv_timeout(EVENT_WAIT).expect("cloud engine creation"))
        .collect();
    assert_eq!(got, expected);
}

fn start_harness(label: &str) -> CloudHarness {
    let dir = TempDir::new(label);
    let catalog = ModelCatalog::new(vec![
        cloud_descriptor(CLOUD_A_ID, "cloud-provider-a", "provider_a.api_key"),
        cloud_descriptor(CLOUD_B_ID, "cloud-provider-b", "provider_b.api_key"),
        local_backup_descriptor(),
        uninstalled_local_descriptor(),
    ])
    .unwrap();
    let secrets = Arc::new(FakeSecretStore::default());
    let models = Arc::new(
        LocalModelStore::new(
            catalog.clone(),
            dir.0.clone(),
            &ModelsConfig::bundled().unwrap().download,
            Vec::new(),
        )
        .unwrap()
        .with_secrets(Arc::clone(&secrets) as Arc<dyn SecretStore>),
    );
    let hotkeys = DrivenHotkeys::new();
    let injector = RecordingInjector::new();
    let local_backend: Arc<dyn ModelBackend> = Arc::new(StubBackend {
        text: "Local fallback text".to_owned(),
        loads: Arc::new(AtomicUsize::new(0)),
    });
    let replies = Arc::new(Mutex::new(HashMap::<String, CloudReply>::new()));
    let cloud_calls = Arc::new(Mutex::new(Vec::<String>::new()));
    let (created_tx, created_rx) = channel();
    let (replies_ref, calls_ref) = (Arc::clone(&replies), Arc::clone(&cloud_calls));
    let factory: CloudEngineFactory = Arc::new(move |descriptor, secrets, _clock, _config| {
        let caps = cloud_capabilities_of(&descriptor)?;
        let secret_key = descriptor
            .engine_setting("secretKey")
            .unwrap_or_default()
            .to_owned();
        let _ = created_tx.send(descriptor.id.as_str().to_owned());
        Ok(Arc::new(FakeCloudEngine {
            model: descriptor,
            caps,
            secret_key,
            secrets,
            replies: Arc::clone(&replies_ref),
            calls: Arc::clone(&calls_ref),
        }))
    });

    let deps = RuntimeDeps {
        audio: Arc::new(FixedAudio),
        system_audio: None,
        injector: Arc::clone(&injector) as Arc<dyn TextInjector>,
        hotkeys: Arc::clone(&hotkeys) as Arc<dyn HotkeySource>,
        models: models as Arc<dyn ModelStore>,
        secrets: Some(Arc::clone(&secrets) as Arc<dyn SecretStore>),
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
            backends: Some(vec![local_backend]),
            splitter: Some(Arc::new(PassThroughSplitter)),
            cloud_engine_factory: Some(factory),
            ..TestOverrides::default()
        },
        Arc::new(move |event| {
            let _ = tx.send(event.clone());
        }),
    );

    CloudHarness {
        _dir: dir,
        runtime,
        hotkeys,
        injector,
        secrets,
        replies,
        cloud_calls,
        created_rx,
        rx,
    }
}

struct LocalChainHarness {
    _dir: TempDir,
    runtime: DictationRuntime,
    hotkeys: Arc<DrivenHotkeys>,
    injector: Arc<RecordingInjector>,
    clock: Arc<ManualClock>,
    local_replies: Arc<Mutex<HashMap<String, LocalReply>>>,
    local_calls: Arc<Mutex<Vec<String>>>,
    rx: Receiver<RuntimeEvent>,
}

fn start_local_chain_harness(label: &str, failures_before_skip: u32) -> LocalChainHarness {
    let dir = TempDir::new(label);
    let catalog = ModelCatalog::new(vec![
        ready_local_descriptor(LOCAL_06B_ID, "sherpa-onnx"),
        ready_local_descriptor(LOCAL_17B_ID, "llama-cpp"),
    ])
    .unwrap();
    let models = Arc::new(
        LocalModelStore::new(
            catalog.clone(),
            dir.0.join("store"),
            &ModelsConfig::bundled().unwrap().download,
            Vec::new(),
        )
        .unwrap(),
    );
    let import_src = dir.0.join("import-src");
    std::fs::create_dir_all(&import_src).unwrap();
    std::fs::write(import_src.join("weights.bin"), b"test-weights").unwrap();
    models
        .import_local(&ModelId::new(LOCAL_06B_ID), &import_src)
        .unwrap();
    models
        .import_local(&ModelId::new(LOCAL_17B_ID), &import_src)
        .unwrap();
    let hotkeys = DrivenHotkeys::new();
    let injector = RecordingInjector::new();
    let clock = Arc::new(ManualClock::new(10_000));
    let local_replies = Arc::new(Mutex::new(HashMap::<String, LocalReply>::new()));
    let local_calls = Arc::new(Mutex::new(Vec::<String>::new()));

    let sherpa: Arc<dyn ModelBackend> = Arc::new(ScriptedLocalBackend {
        engine_id: "sherpa-onnx".to_owned(),
        replies: Arc::clone(&local_replies),
        calls: Arc::clone(&local_calls),
    });
    let llama: Arc<dyn ModelBackend> = Arc::new(ScriptedLocalBackend {
        engine_id: "llama-cpp".to_owned(),
        replies: Arc::clone(&local_replies),
        calls: Arc::clone(&local_calls),
    });

    let mut config = RuntimeConfig::bundled().unwrap();
    config.asr_fallback = AsrFallbackConfig {
        failures_before_skip,
        skip_duration_ms: 60_000,
    };

    let deps = RuntimeDeps {
        audio: Arc::new(FixedAudio),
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
        config,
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
            backends: Some(vec![sherpa, llama]),
            splitter: Some(Arc::new(PassThroughSplitter)),
            clock: Some(Arc::clone(&clock) as Arc<dyn Clock>),
            ..TestOverrides::default()
        },
        Arc::new(move |event| {
            let _ = tx.send(event.clone());
        }),
    );

    LocalChainHarness {
        _dir: dir,
        runtime,
        hotkeys,
        injector,
        clock,
        local_replies,
        local_calls,
        rx,
    }
}

#[test]
fn cloud_model_requires_secret_to_create_and_runs_once_secret_is_present() {
    let h = start_harness("cloud-secret-check");
    let mut ts = 1;

    h.runtime.configure(make_setup(CLOUD_A_ID, &[], false));
    assert_eq!(wait_failed(&h.rx).kind, ErrorKind::SecretMissing);
    assert!(h.created_rx.try_recv().is_err());

    tap(&h.hotkeys, &mut ts);
    assert_eq!(wait_start_failed(&h.rx).kind, ErrorKind::SecretMissing);

    h.secrets.set("provider_a.api_key", "secret-token-a");
    h.replies.lock().unwrap().insert(
        CLOUD_A_ID.to_owned(),
        CloudReply::Text("Cloud A hello".to_owned()),
    );
    h.runtime.configure(make_setup(CLOUD_A_ID, &[], false));
    wait_created(&h.created_rx, &[CLOUD_A_ID]);

    complete_dictation(&h.hotkeys, &h.rx, &mut ts);
    assert_eq!(h.injector.take(), ["Cloud A hello"]);
    assert_eq!(*h.cloud_calls.lock().unwrap(), [CLOUD_A_ID]);

    h.secrets.delete("provider_a.api_key");
    tap(&h.hotkeys, &mut ts);
    assert_eq!(wait_start_failed(&h.rx).kind, ErrorKind::SecretMissing);
}

#[test]
fn secret_store_unsupported_or_failure_propagates_without_masking() {
    let h = start_harness("cloud-secret-errors");
    let mut ts = 1;
    h.secrets.fail_with(AppError::unsupported(
        "secret store unsupported on platform",
    ));
    h.runtime.configure(make_setup(CLOUD_A_ID, &[], false));
    assert_eq!(wait_failed(&h.rx).kind, ErrorKind::Unsupported);

    tap(&h.hotkeys, &mut ts);
    let err = wait_for(&h.rx, |event| match event {
        RuntimeEvent::ModelUnavailable(error) => Some(error),
        RuntimeEvent::StartFailed(error) => {
            panic!("primary setup error must emit ModelUnavailable, not StartFailed: {error}")
        }
        RuntimeEvent::ModelMissing => panic!("unexpected ModelMissing event"),
        _ => None,
    });
    assert_eq!(err.kind, ErrorKind::Unsupported);
}
