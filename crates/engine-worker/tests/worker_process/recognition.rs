use std::env;
use std::sync::Arc;

use asr_local::{LocalAsrEngine, RecognitionTuning};
use dictation_api::fakes::FakeClock;
use dictation_api::{AsrEngine, ModelStore};
use dictation_types::{ErrorKind, Language, Term, TermId, TermKind};
use model_store::{LocalModelStore, ModelCatalog, ModelsConfig};

use crate::support::{
    ENGINE, SEGMENTS_REPLY_FLAG, engine_for, engine_with, entry, field, folder, is_running,
    options, sound, tuning, worker_backend,
};

pub fn what_is_recognised_arrives_intact() {
    let model = entry("model-a", "ok");
    let engine = engine_for(&model);
    let samples = sound(0.125);
    let expected: f64 = samples.iter().map(|s| f64::from(*s)).sum();

    let text = engine
        .transcribe(&samples, options("ta+sw"))
        .unwrap()
        .raw_text;

    assert_eq!(field(&text, "n"), "4000", "{text}");
    assert_eq!(field(&text, "rate"), "16000", "{text}");
    assert_eq!(field(&text, "sum"), format!("{expected:.4}"), "{text}");
    assert_eq!(field(&text, "langs"), "ta+sw", "{text}");
    assert_eq!(field(&text, "from"), folder(&model).display().to_string());
    assert_eq!(field(&text, "share"), "0.25", "{text}");
    assert_eq!(field(&text, "on"), "test-processor", "{text}");
    assert_ne!(
        field(&text, "pid"),
        std::process::id().to_string(),
        "{text}"
    );
}

pub fn per_engine_execution_provider_reaches_the_worker_for_that_engine() {
    let model = entry("model-a", "ok");
    let specific = RecognitionTuning {
        execution_providers: std::collections::BTreeMap::from([
            (ENGINE.to_owned(), "engine-specific-device".to_owned()),
            ("another-engine".to_owned(), "other-device".to_owned()),
        ]),
        ..tuning()
    };
    let engine = engine_with(&model, specific);
    let text = engine
        .transcribe(&sound(0.0), options("is"))
        .unwrap()
        .raw_text;
    assert_eq!(field(&text, "on"), "engine-specific-device", "{text}");

    let missing = RecognitionTuning {
        execution_providers: std::collections::BTreeMap::from([(
            "another-engine".to_owned(),
            "other-device".to_owned(),
        )]),
        ..tuning()
    };
    let engine = engine_with(&model, missing);
    let err = engine
        .transcribe(&sound(0.0), options("is"))
        .expect_err("an engine missing from execution_providers must fail");
    assert_eq!(err.kind, ErrorKind::Validation, "{err}");
    assert!(err.message.contains(ENGINE), "{err}");
}

pub fn words_to_listen_for_reach_the_engine_unless_switched_off() {
    let engine = engine_for(&entry("model-a", "ok"));
    let language = Language::parse("is").unwrap();
    let term = |number: &str, word: &str| {
        Term::new(
            TermId::new(number),
            word,
            TermKind::default(),
            language.clone(),
        )
        .unwrap()
    };
    let mut opts = options("is");
    let mut off = term("2", "Hafnarfjörður");
    off.enabled = false;
    opts.hotwords = vec![term("1", "Þingvellir"), off, term("3", "Eyjafjallajökull")];
    let text = engine.transcribe(&sound(0.0), opts).unwrap().raw_text;
    assert_eq!(field(&text, "hot"), "Þingvellir|Eyjafjallajökull", "{text}");

    let text = engine
        .transcribe(&sound(0.0), options("is"))
        .unwrap()
        .raw_text;
    assert_eq!(field(&text, "hot"), "", "{text}");
}

pub fn one_worker_serves_recognition_after_recognition() {
    let engine = engine_for(&entry("model-a", "ok"));
    let first = engine
        .transcribe(&sound(0.0), options("is"))
        .unwrap()
        .raw_text;
    let second = engine
        .transcribe(&sound(0.5), options("sw"))
        .unwrap()
        .raw_text;
    assert_eq!(field(&first, "pid"), field(&second, "pid"));
    assert_ne!(field(&first, "sum"), field(&second, "sum"));
}

pub fn what_an_engine_prints_on_the_reply_stream_is_not_taken_for_a_reply() {
    let engine = engine_for(&entry("model-a", "chatter"));
    let text = engine
        .transcribe(&sound(0.0), options("is"))
        .unwrap()
        .raw_text;
    assert_eq!(field(&text, "n"), "4000", "{text}");
}

pub fn a_system_provided_model_loads_and_recognises_in_a_worker_without_a_local_folder() {
    let mut model = entry("system-model", "ok");
    model.files.clear();
    model.named_paths.clear();
    model.provided_by_system = true;
    model.validate().unwrap();

    let root = env::temp_dir().join(format!("engine-worker-system-model-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let catalog = ModelCatalog::new(vec![model.clone()]).unwrap();
    let store = Arc::new(
        LocalModelStore::new(
            catalog,
            root.clone(),
            &ModelsConfig::bundled().unwrap().download,
            Vec::new(),
        )
        .unwrap(),
    );
    assert_eq!(store.local_path(&model.id).unwrap(), None);
    assert!(
        store
            .get_status(&model.id)
            .unwrap()
            .unwrap()
            .state
            .is_installed()
    );

    let engine = LocalAsrEngine::new(
        worker_backend(),
        Arc::clone(&store) as Arc<dyn ModelStore>,
        Arc::new(FakeClock::new(1_000_000)),
        model.clone(),
        tuning(),
    )
    .unwrap();
    let samples = sound(0.125);
    let expected: f64 = samples.iter().map(|s| f64::from(*s)).sum();

    let text = engine
        .transcribe(&samples, options("ta+sw"))
        .unwrap()
        .raw_text;

    assert_eq!(field(&text, "n"), "4000", "{text}");
    assert_eq!(field(&text, "rate"), "16000", "{text}");
    assert_eq!(field(&text, "sum"), format!("{expected:.4}"), "{text}");
    assert_eq!(field(&text, "langs"), "ta+sw", "{text}");
    assert_eq!(field(&text, "from"), "", "{text}");
    let pid = field(&text, "pid").to_owned();
    assert_ne!(pid, std::process::id().to_string(), "{text}");
    assert!(engine.is_loaded());
    assert!(
        store
            .get_status(&model.id)
            .unwrap()
            .unwrap()
            .state
            .is_loaded()
    );

    assert!(engine.unload().unwrap());
    assert!(!is_running(&pid), "the worker outlived its model");
    let _ = std::fs::remove_dir_all(&root);
}

pub fn batch_text_segments_reply_preserves_segments_for_rust_text_joining() {
    let model = entry("model-segments", "ok");
    let engine = engine_for(&model);
    // SAFETY: worker_process runs tests sequentially on one thread.
    unsafe { env::set_var(SEGMENTS_REPLY_FLAG, "1") };
    engine.load().expect("segments worker loads");
    // SAFETY: restore immediately after spawning the helper.
    unsafe { env::remove_var(SEGMENTS_REPLY_FLAG) };

    let spaced = engine
        .transcribe(&sound(0.0), options("is"))
        .expect("spaced segments transcribe");
    assert_eq!(spaced.segments.len(), 6);
    assert!(spaced.segments.iter().all(|s| s.is_final));
    assert_eq!(
        text::join_segment_texts(&spaced.segments),
        "He said \"hello, world\""
    );

    let unspaced = engine
        .transcribe(&sound(0.0), options("is"))
        .expect("unspaced segments transcribe");
    assert_eq!(unspaced.segments.len(), 2);
    assert_eq!(text::join_segment_texts(&unspaced.segments), "你好世界");

    let empty = engine
        .transcribe(&sound(0.0), options("is"))
        .expect("blank segments produce empty transcript");
    assert!(empty.segments.is_empty());
    assert!(empty.raw_text.is_empty());
}
