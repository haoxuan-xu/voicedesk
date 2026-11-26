mod cloud;
pub(in crate::runtime) mod fakes;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use asr_cloud::CloudAsrConfig;
use asr_local::{ModelBackend, RecognitionTuning};
use audio::AudioConfig;
use dictation_api::{HotkeySource, LlmEngine, ModelStore, TextInjector};
use dictation_types::{
    HotkeyBinding, HotkeyTriggerMode, InsertMethod, KeyCode, Language, Languages, LlmCapability,
    ModelDescriptor, ModelId, ModelKind, OutputTiming, PlatformTarget, ProviderId, RecordingSource,
    ShortcutId, ShortcutState, Term, TermId, TermKind, TermSource, UserSettings,
};
use llm_cloud::CloudLlmConfig;
use llm_local::LlmLocalConfig;
use model_store::{LocalModelStore, ModelCatalog, ModelsConfig};
use pipeline::{PipelineConfig, PipelineEvent};

use self::fakes::{
    ASR_ENGINE_ID, DICTATE_SHORTCUT_ID, DrivenHotkeys, FixedAudio, LLM_ENGINE_ID,
    PassThroughSplitter, RecordingInjector, RecordingLlm, StubBackend, TempDir,
};
use super::{DictationRuntime, DictationSetup, RuntimeEvent, TestOverrides};
use crate::{RuntimeConfig, RuntimeDeps};

const ASR_MODEL_ID: &str = "asr-test";
const LLM_MODEL_ID: &str = "llm-test";
const TRANSLATE_ONLY_LLM_ID: &str = "translate-only-llm";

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
    let llm = ModelDescriptor {
        id: ModelId::new(LLM_MODEL_ID),
        name: "Test LLM".to_owned(),
        kind: ModelKind::Llm,
        engine: ProviderId::new(LLM_ENGINE_ID),
        group: None,
        license: None,
        capabilities: vec![
            LlmCapability::Correct,
            LlmCapability::Translate,
            LlmCapability::Ask,
        ],
        recommended_for: Vec::new(),
        files: Vec::new(),
        provided_by_system: true,
        runs_in_cloud: false,
        named_paths: Vec::new(),
        engine_settings: Vec::new(),
        supported_platforms: PlatformTarget::ALL.to_vec(),
        supported_languages: Vec::new(),
    };
    let translate_only = ModelDescriptor {
        id: ModelId::new(TRANSLATE_ONLY_LLM_ID),
        name: "Translate Only LLM".to_owned(),
        kind: ModelKind::Llm,
        engine: ProviderId::new(LLM_ENGINE_ID),
        group: None,
        license: None,
        capabilities: vec![LlmCapability::Translate],
        recommended_for: vec![LlmCapability::Translate],
        files: Vec::new(),
        provided_by_system: true,
        runs_in_cloud: false,
        named_paths: Vec::new(),
        engine_settings: Vec::new(),
        supported_platforms: PlatformTarget::ALL.to_vec(),
        supported_languages: Vec::new(),
    };
    ModelCatalog::new(vec![asr, llm, translate_only]).unwrap()
}

fn setup(llm_model: Option<&str>, correction_prompt: Option<&str>) -> DictationSetup {
    let mut settings = UserSettings::new(Languages::parse("en").unwrap());
    settings.asr_model_id = Some(ModelId::new(ASR_MODEL_ID));
    settings.llm_model_id = llm_model.map(ModelId::new);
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
        correction_prompt: correction_prompt.map(str::to_owned),
        correction_dictionary_template: None,
        modes: Vec::new(),
        cloud_asrs: Vec::new(),
        custom_llms: Vec::new(),
        learning_enabled: false,
    }
}

const EVENT_WAIT: Duration = Duration::from_secs(4);

fn wait_for(rx: &Receiver<RuntimeEvent>, mut predicate: impl FnMut(&RuntimeEvent) -> bool) {
    loop {
        let event = rx
            .recv_timeout(EVENT_WAIT)
            .expect("timed out waiting for runtime event");
        if predicate(&event) {
            return;
        }
    }
}

fn run_one_dictation(hotkeys: &DrivenHotkeys, rx: &Receiver<RuntimeEvent>, base_ms: u64) -> bool {
    hotkeys.press(ShortcutState::Pressed, base_ms);
    hotkeys.press(ShortcutState::Released, base_ms + 1);
    wait_for(rx, |event| matches!(event, RuntimeEvent::Listening(_)));

    hotkeys.press(ShortcutState::Pressed, base_ms + 2);
    hotkeys.press(ShortcutState::Released, base_ms + 3);

    loop {
        match rx
            .recv_timeout(EVENT_WAIT)
            .expect("timed out waiting for completion")
        {
            RuntimeEvent::Dictation(PipelineEvent::Completed { outcome }) => {
                return outcome.corrected;
            }
            RuntimeEvent::Dictation(PipelineEvent::Failed { error, .. }) => {
                panic!("unexpected pipeline failure: {error}");
            }
            RuntimeEvent::Failed(error) => panic!("unexpected runtime failure: {error}"),
            _ => {}
        }
    }
}

fn start_harness(
    label: &str,
    spoken: &str,
    pipeline_config: PipelineConfig,
    llm_resolver: Option<super::LlmResolver>,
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
        text: spoken.to_owned(),
        loads: Arc::clone(&loads),
    });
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
        pipeline_config,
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
            llm_resolver,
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
fn without_selected_llm_or_when_disabled_dictation_skips_correction() {
    let llm = RecordingLlm::replying("We meet at 3 pm");
    let llm_for_resolver = Arc::clone(&llm);
    let (_dir, runtime, hotkeys, injector, _loads, rx) = start_harness(
        "no-llm",
        "We meet at three pm",
        PipelineConfig::bundled().unwrap(),
        Some(Arc::new(move |_| {
            Some(Arc::clone(&llm_for_resolver) as Arc<dyn LlmEngine>)
        })),
    );

    runtime.configure(setup(None, Some("Fix typos only.")));
    wait_for(&rx, |event| matches!(event, RuntimeEvent::ModelLoaded(_)));

    assert!(!run_one_dictation(&hotkeys, &rx, 1));
    assert_eq!(injector.take(), ["We meet at three pm"]);
    assert!(llm.calls().is_empty());

    runtime.configure(setup(Some(LLM_MODEL_ID), None));
    assert!(!run_one_dictation(&hotkeys, &rx, 5));
    assert_eq!(injector.take(), ["We meet at three pm"]);
    assert!(llm.calls().is_empty());
}

#[test]
fn enabled_available_llm_passes_prompt_model_id_and_pipeline_tuning() {
    let custom_pipeline = PipelineConfig::from_json(
        r#"{"correction":{"timeoutMs":4500,"maxChangeRatio":0.25,"skipUnderChars":10,"maxChunkChars":220},"mode":{"timeoutMs":15000,"streamIdleTimeoutMs":30000,"streamMaxDurationMs":120000,"maxChunkChars":220},"partial":{"minIntervalMs":100,"pollIntervalMs":50,"aheadIntervalMs":750},"continuation":{"spaceWindowMs":30000}}"#,
    )
    .unwrap();
    let llm = RecordingLlm::replying("We meet at 3 pm today");
    let llm_for_resolver = Arc::clone(&llm);
    let (_dir, runtime, hotkeys, injector, loads, rx) = start_harness(
        "available-llm",
        "We meet at three pm today",
        custom_pipeline,
        Some(Arc::new(move |_| {
            Some(Arc::clone(&llm_for_resolver) as Arc<dyn LlmEngine>)
        })),
    );

    runtime.configure(setup(Some(LLM_MODEL_ID), Some("Fix typos only.")));
    wait_for(&rx, |event| matches!(event, RuntimeEvent::ModelLoaded(_)));

    assert!(run_one_dictation(&hotkeys, &rx, 1));
    assert_eq!(injector.take(), ["We meet at 3 pm today"]);
    let calls = llm.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].model_id, Some(ModelId::new(LLM_MODEL_ID)));
    assert_eq!(calls[0].messages[0].content, "Fix typos only.");
    assert_eq!(calls[0].messages[1].content, "We meet at three pm today");

    runtime.configure(setup(Some(LLM_MODEL_ID), None));
    assert!(!run_one_dictation(&hotkeys, &rx, 5));
    assert_eq!(injector.take(), ["We meet at three pm today"]);
    assert_eq!(llm.calls().len(), 1);

    runtime.configure(setup(Some(LLM_MODEL_ID), Some("Fix mistakes only.")));
    assert!(run_one_dictation(&hotkeys, &rx, 9));
    assert_eq!(injector.take(), ["We meet at 3 pm today"]);
    assert_eq!(llm.calls().len(), 2);
    assert_eq!(llm.calls()[1].messages[0].content, "Fix mistakes only.");
    assert_eq!(loads.load(Ordering::SeqCst), 1);

    let stricter = PipelineConfig::from_json(
        r#"{"correction":{"timeoutMs":4500,"maxChangeRatio":0.5,"skipUnderChars":30,"maxChunkChars":220},"mode":{"timeoutMs":15000,"streamIdleTimeoutMs":30000,"streamMaxDurationMs":120000,"maxChunkChars":220},"partial":{"minIntervalMs":100,"pollIntervalMs":50,"aheadIntervalMs":750},"continuation":{"spaceWindowMs":30000}}"#,
    )
    .unwrap();
    let skipped_llm = RecordingLlm::replying("We meet at 3 pm today");
    let skipped_resolver = Arc::clone(&skipped_llm);
    let (_dir2, runtime2, hotkeys2, injector2, _loads2, rx2) = start_harness(
        "tuning-skip",
        "We meet at three pm today",
        stricter,
        Some(Arc::new(move |_| {
            Some(Arc::clone(&skipped_resolver) as Arc<dyn LlmEngine>)
        })),
    );
    runtime2.configure(setup(Some(LLM_MODEL_ID), Some("Fix typos only.")));
    wait_for(&rx2, |event| matches!(event, RuntimeEvent::ModelLoaded(_)));
    assert!(!run_one_dictation(&hotkeys2, &rx2, 1));
    assert_eq!(injector2.take(), ["We meet at three pm today"]);
    assert!(skipped_llm.calls().is_empty());
}

#[test]
fn missing_helper_or_unavailable_llm_leaves_dictation_working_without_error() {
    let (_dir, runtime, hotkeys, injector, _loads, rx) = start_harness(
        "missing-helper",
        "We meet at noon",
        PipelineConfig::bundled().unwrap(),
        None,
    );
    runtime.configure(setup(Some(LLM_MODEL_ID), Some("Fix typos only.")));
    wait_for(&rx, |event| matches!(event, RuntimeEvent::ModelLoaded(_)));
    assert!(!run_one_dictation(&hotkeys, &rx, 1));
    assert_eq!(injector.take(), ["We meet at noon"]);

    let (_dir2, runtime2, hotkeys2, injector2, _loads2, rx2) = start_harness(
        "unavailable-llm",
        "We meet at noon",
        PipelineConfig::bundled().unwrap(),
        Some(Arc::new(|_| None)),
    );
    runtime2.configure(setup(Some(LLM_MODEL_ID), Some("Fix typos only.")));
    wait_for(&rx2, |event| matches!(event, RuntimeEvent::ModelLoaded(_)));
    assert!(!run_one_dictation(&hotkeys2, &rx2, 1));
    assert_eq!(injector2.take(), ["We meet at noon"]);
}

#[test]
fn non_hotword_asr_model_still_uses_dictionary_in_cleaning_and_correction_prompt() {
    let llm = RecordingLlm::replying("We use VoiceDeck with PostgreSQL.");
    let llm_for_resolver = Arc::clone(&llm);
    let (_dir, runtime, hotkeys, injector, _loads, rx) = start_harness(
        "dict-non-hotword",
        "We use say so with post gres",
        PipelineConfig::bundled().unwrap(),
        Some(Arc::new(move |_| {
            Some(Arc::clone(&llm_for_resolver) as Arc<dyn LlmEngine>)
        })),
    );

    let mut cfg = setup(Some(LLM_MODEL_ID), Some("Fix mistakes only."));
    cfg.correction_dictionary_template = Some("Glossary: {terms}".to_owned());
    cfg.terms = vec![
        Term::new(TermId::new("t1"), "VoiceDeck", TermKind::ProperNoun, None)
            .unwrap()
            .with_aliases(["say so", "赛索"]),
        Term::new(TermId::new("t2"), "PostgreSQL", TermKind::ProperNoun, None)
            .unwrap()
            .with_source(TermSource::Learned)
            .with_aliases(["post gres"]),
    ];
    runtime.configure(cfg);
    wait_for(&rx, |event| matches!(event, RuntimeEvent::ModelLoaded(_)));

    assert!(run_one_dictation(&hotkeys, &rx, 1));
    assert_eq!(injector.take(), ["We use VoiceDeck with PostgreSQL."]);
    let calls = llm.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].messages[0].content,
        "Fix mistakes only.\n\nGlossary: VoiceDeck (say so, 赛索), PostgreSQL (post gres)"
    );
    assert_eq!(
        calls[0].messages[1].content,
        "We use VoiceDeck with PostgreSQL"
    );
}

#[test]
fn translate_only_model_is_skipped_for_correction_and_unload_llm_disconnects_active_model() {
    let llm = RecordingLlm::replying("Original text.");
    let llm_for_resolver = Arc::clone(&llm);
    let (_dir, runtime, hotkeys, injector, _loads, rx) = start_harness(
        "capability-and-unload",
        "Original txt.",
        PipelineConfig::bundled().unwrap(),
        Some(Arc::new(move |_| {
            Some(Arc::clone(&llm_for_resolver) as Arc<dyn LlmEngine>)
        })),
    );

    runtime.configure(setup(
        Some(TRANSLATE_ONLY_LLM_ID),
        Some("Fix mistakes only."),
    ));
    wait_for(&rx, |event| matches!(event, RuntimeEvent::ModelLoaded(_)));
    assert!(!run_one_dictation(&hotkeys, &rx, 1));
    assert_eq!(injector.take(), ["Original txt."]);
    assert!(llm.calls().is_empty());

    runtime.configure(setup(Some(LLM_MODEL_ID), Some("Fix mistakes only.")));
    assert!(run_one_dictation(&hotkeys, &rx, 2));
    assert_eq!(injector.take(), ["Original text."]);
    assert_eq!(llm.calls().len(), 1);

    runtime.unload_llm(&ModelId::new(LLM_MODEL_ID));
    assert!(!run_one_dictation(&hotkeys, &rx, 3));
    assert_eq!(injector.take(), ["Original txt."]);
    assert_eq!(llm.calls().len(), 1);
}
