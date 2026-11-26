use std::collections::BTreeMap;
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};

use asr_cloud::CloudAsrConfig;
use asr_local::RecognitionTuning;
use audio::AudioConfig;
use dictation_api::{HotkeySource, TextInjector};
use dictation_types::{
    Language, ModelDescriptor, ModelId, ModelKind, PlatformTarget, ProviderId, ShortcutState, Term,
    TermId, TermKind, TermSource,
};
use llm_cloud::CloudLlmConfig;
use llm_local::LlmLocalConfig;
use model_store::ModelCatalog;
use pipeline::{PipelineConfig, PipelineEvent};

use super::super::super::llm_tests::fakes::{
    ASR_ENGINE_ID, DrivenHotkeys, FixedAudio, PassThroughSplitter, RecordingInjector,
};
use super::super::super::{DictationRuntime, RuntimeEvent, TestOverrides};
use super::{EVENT_WAIT, ReadyStore, StaticBackend, setup_for};
use crate::{RuntimeConfig, RuntimeDeps};

fn asr_model(id: &str, supports_hotwords: bool) -> ModelDescriptor {
    ModelDescriptor {
        id: ModelId::new(id),
        name: id.to_owned(),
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
            ("supportsHotwords".to_owned(), supports_hotwords.to_string()),
        ],
        supported_platforms: PlatformTarget::ALL.to_vec(),
        supported_languages: vec![Language::parse("pt").unwrap()],
    }
}

#[test]
fn learned_terms_are_omitted_from_asr_hotwords_but_still_restored_in_cleaning() {
    let catalog = ModelCatalog::new(vec![
        asr_model("with-hotwords", true),
        asr_model("no-hotwords", false),
    ])
    .unwrap();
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
                "Recognised speech",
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
    let mut run_once = || {
        hotkeys.press(ShortcutState::Pressed, ts);
        hotkeys.press(ShortcutState::Released, ts + 1);
        ts += 2;
        loop {
            if matches!(
                rx.recv_timeout(EVENT_WAIT).unwrap(),
                RuntimeEvent::Listening(_)
            ) {
                break;
            }
        }
        hotkeys.press(ShortcutState::Pressed, ts);
        hotkeys.press(ShortcutState::Released, ts + 1);
        ts += 2;
        loop {
            if matches!(
                rx.recv_timeout(EVENT_WAIT).unwrap(),
                RuntimeEvent::Dictation(PipelineEvent::Completed { .. })
            ) {
                break;
            }
        }
    };
    let wait_loaded = || loop {
        if matches!(
            rx.recv_timeout(EVENT_WAIT).unwrap(),
            RuntimeEvent::ModelLoaded(_)
        ) {
            break;
        }
    };

    let manual = Term::new(
        TermId::new("manual-1"),
        "Reykjavik",
        TermKind::Word,
        Language::parse("pt").unwrap(),
    )
    .unwrap()
    .with_source(TermSource::Manual)
    .with_aliases(["recognised"]);
    let learned = Term::new(
        TermId::new("learned-1"),
        "completed",
        TermKind::Word,
        Language::parse("pt").unwrap(),
    )
    .unwrap()
    .with_source(TermSource::Learned)
    .with_aliases(["speech"]);

    let mut cfg = setup_for("with-hotwords", "pt");
    cfg.terms = vec![manual.clone(), learned.clone()];
    runtime.configure(cfg);
    wait_loaded();
    run_once();
    assert_eq!(injector.take(), ["Reykjavik completed"]);
    {
        let recorded = seen.lock().unwrap();
        assert_eq!(recorded.len(), 1);
        assert_eq!(recorded[0].hotwords.len(), 1);
        assert_eq!(recorded[0].hotwords[0].canonical, "Reykjavik");
    }

    let mut cfg = setup_for("with-hotwords", "pt");
    cfg.terms = vec![learned.clone()];
    runtime.configure(cfg);
    run_once();
    assert_eq!(injector.take(), ["Recognised completed"]);
    {
        let recorded = seen.lock().unwrap();
        assert_eq!(recorded.len(), 2);
        assert!(recorded[1].hotwords.is_empty());
    }

    let mut cfg = setup_for("no-hotwords", "pt");
    cfg.terms = vec![manual, learned];
    runtime.configure(cfg);
    wait_loaded();
    run_once();
    assert_eq!(injector.take(), ["Reykjavik completed"]);
    {
        let recorded = seen.lock().unwrap();
        assert_eq!(recorded.len(), 3);
        assert!(recorded[2].hotwords.is_empty());
    }
}
