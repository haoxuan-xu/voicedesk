use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use asr_cloud::CloudAsrConfig;
use asr_local::RecognitionTuning;
use audio::AudioConfig;
use dictation_api::{HotkeySource, TextInjector};
use dictation_types::{
    ErrorKind, Language, ModelDescriptor, ModelId, ModelKind, PlatformTarget, ProviderId,
    ShortcutState,
};
use llm_cloud::CloudLlmConfig;
use llm_local::LlmLocalConfig;
use model_store::ModelCatalog;
use pipeline::{PipelineConfig, PipelineEvent};

use super::{EVENT_WAIT, ReadyStore, StaticBackend, setup_for};
use crate::runtime::llm_tests::fakes::{
    ASR_ENGINE_ID, DrivenHotkeys, FixedAudio, PassThroughSplitter, RecordingInjector,
};
use crate::runtime::{DictationRuntime, RuntimeEvent, TestOverrides};
use crate::{RuntimeConfig, RuntimeDeps};

fn model_with_languages(id: &str, languages: &[&str], mixing: &str) -> ModelDescriptor {
    let model = ModelDescriptor {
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
            ("languageMixing".to_owned(), mixing.to_owned()),
        ],
        supported_platforms: PlatformTarget::ALL.to_vec(),
        supported_languages: languages
            .iter()
            .map(|code| Language::parse(code).unwrap())
            .collect(),
    };
    model.validate().unwrap();
    model
}

#[test]
fn primary_filters_unsupported_languages_preserving_user_order_and_fails_only_when_none_supported()
{
    let catalog = ModelCatalog::new(vec![
        model_with_languages("mixed-pt-ko", &["pt", "ko"], "mixed"),
        model_with_languages("one-pt-ko", &["pt", "ko"], "one"),
    ])
    .unwrap();
    let hotkeys = DrivenHotkeys::new();
    let injector = RecordingInjector::new();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (tx, rx) = std::sync::mpsc::channel();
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
                "Filtered ok",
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

    runtime.configure(setup_for("mixed-pt-ko", "sv+ko-KR+fi+pt-BR"));
    loop {
        if matches!(
            rx.recv_timeout(EVENT_WAIT).unwrap(),
            RuntimeEvent::ModelLoaded(_)
        ) {
            break;
        }
    }
    tap();
    loop {
        match rx.recv_timeout(EVENT_WAIT).unwrap() {
            RuntimeEvent::Listening(_) => break,
            RuntimeEvent::StartFailed(err) => panic!("must filter unsupported languages: {err}"),
            _ => {}
        }
    }
    tap();
    loop {
        match rx.recv_timeout(EVENT_WAIT).unwrap() {
            RuntimeEvent::Dictation(PipelineEvent::Completed { .. }) => break,
            RuntimeEvent::Dictation(PipelineEvent::Failed { error, .. }) => panic!("{error}"),
            _ => {}
        }
    }
    assert_eq!(injector.take(), ["Filtered ok"]);

    runtime.configure(setup_for("one-pt-ko", "sv+pt-BR+fi"));
    loop {
        if matches!(
            rx.recv_timeout(EVENT_WAIT).unwrap(),
            RuntimeEvent::ModelLoaded(_)
        ) {
            break;
        }
    }
    tap();
    loop {
        match rx.recv_timeout(EVENT_WAIT).unwrap() {
            RuntimeEvent::Listening(_) => break,
            RuntimeEvent::StartFailed(err) => {
                panic!("one remaining supported language must succeed: {err}")
            }
            _ => {}
        }
    }
    tap();
    loop {
        match rx.recv_timeout(EVENT_WAIT).unwrap() {
            RuntimeEvent::Dictation(PipelineEvent::Completed { .. }) => break,
            RuntimeEvent::Dictation(PipelineEvent::Failed { error, .. }) => panic!("{error}"),
            _ => {}
        }
    }
    assert_eq!(injector.take(), ["Filtered ok"]);

    runtime.configure(setup_for("one-pt-ko", "sv+ko+pt"));
    tap();
    let combo_err = loop {
        match rx.recv_timeout(EVENT_WAIT).unwrap() {
            RuntimeEvent::StartFailed(err) => break err,
            RuntimeEvent::Listening(_) => panic!("two supported languages on one-language engine"),
            _ => {}
        }
    };
    assert_eq!(combo_err.kind, ErrorKind::UnsupportedLanguageCombination);

    runtime.configure(setup_for("mixed-pt-ko", "sv+fi"));
    loop {
        if matches!(
            rx.recv_timeout(EVENT_WAIT).unwrap(),
            RuntimeEvent::ModelLoaded(_)
        ) {
            break;
        }
    }
    tap();
    let none_err = loop {
        match rx.recv_timeout(EVENT_WAIT).unwrap() {
            RuntimeEvent::StartFailed(err) => break err,
            RuntimeEvent::Listening(_) => panic!("all unsupported must not start recording"),
            _ => {}
        }
    };
    assert_eq!(none_err.kind, ErrorKind::UnsupportedLanguage);

    let seen_codes: Vec<String> = seen
        .lock()
        .unwrap()
        .iter()
        .map(|opts| opts.languages.code())
        .collect();
    assert_eq!(seen_codes, vec!["ko-KR+pt-BR", "pt-BR"]);
}

#[test]
fn first_only_locale_mapped_model_filters_unsupported_leading_languages_before_locale_check() {
    let model = ModelDescriptor {
        id: ModelId::new("sys-first-only-filtered"),
        name: "System First Only".to_owned(),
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
        ],
        supported_platforms: PlatformTarget::ALL.to_vec(),
        supported_languages: vec![
            Language::parse("zh-CN").unwrap(),
            Language::parse("zh-TW").unwrap(),
            Language::parse("en-US").unwrap(),
        ],
    };
    model.validate().unwrap();
    let catalog = ModelCatalog::new(vec![model]).unwrap();
    let hotkeys = DrivenHotkeys::new();
    let injector = RecordingInjector::new();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (tx, rx) = std::sync::mpsc::channel();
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
                "First only ok",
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

    runtime.configure(setup_for("sys-first-only-filtered", "sv+zh-TW+en-US"));
    loop {
        if matches!(
            rx.recv_timeout(EVENT_WAIT).unwrap(),
            RuntimeEvent::ModelLoaded(_)
        ) {
            break;
        }
    }
    tap();
    loop {
        match rx.recv_timeout(EVENT_WAIT).unwrap() {
            RuntimeEvent::Listening(_) => break,
            RuntimeEvent::StartFailed(err) => {
                panic!("first-only model must filter unsupported leading language: {err}")
            }
            _ => {}
        }
    }
    tap();
    loop {
        match rx.recv_timeout(EVENT_WAIT).unwrap() {
            RuntimeEvent::Dictation(PipelineEvent::Completed { .. }) => break,
            RuntimeEvent::Dictation(PipelineEvent::Failed { error, .. }) => panic!("{error}"),
            _ => {}
        }
    }
    assert_eq!(injector.take(), ["First only ok"]);

    runtime.configure(setup_for("sys-first-only-filtered", "sv+fi"));
    tap();
    let none_err = loop {
        match rx.recv_timeout(EVENT_WAIT).unwrap() {
            RuntimeEvent::StartFailed(err) => break err,
            RuntimeEvent::Listening(_) => panic!("all unsupported must not start recording"),
            _ => {}
        }
    };
    assert_eq!(none_err.kind, ErrorKind::UnsupportedLanguage);

    let seen_opts = seen.lock().unwrap();
    assert_eq!(seen_opts.len(), 1);
    assert_eq!(seen_opts[0].languages.code(), "zh-TW+en-US");
    assert_eq!(seen_opts[0].languages.primary().code(), "zh-TW");
}
