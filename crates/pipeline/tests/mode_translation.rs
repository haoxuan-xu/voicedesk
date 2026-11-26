mod support;

use std::sync::Arc;

use dictation_api::LlmEngine;
use dictation_types::{
    AppError, ErrorKind, Language, LlmChunk, Mode, ModeId, ModelId, TranslationRequest,
};
use pipeline::{DictationState, ModeRequest, PipelineConfig, PipelineEvent};
use support::llm::RecordingLlm;
use support::{Setup, heard, request};

fn translate_mode(target: &str) -> ModeRequest {
    let mut mode = Mode::with_llm(
        ModeId::new("translate"),
        "Translate",
        "Translate to {target_language}: {text}",
    );
    mode.target_language = Some(Language::parse(target).unwrap());
    let mut req = ModeRequest::new(mode, PipelineConfig::bundled().unwrap().mode);
    req.model_id = Some(ModelId::new("system-translate"));
    req
}

#[test]
fn translation_mode_populates_structured_translation_request_from_segments_and_languages() {
    let llm = RecordingLlm::replying(|_| Ok(vec![Ok(LlmChunk::text("Good morning"))]));
    let mut setup = Setup::saying(vec![heard("おはよう", "")]);
    setup.llm = Some(Arc::clone(&llm) as Arc<dyn LlmEngine>);
    let (mut pipeline, _) = setup.build();

    let mut req = request("ja", false);
    req.mode = Some(translate_mode("en"));
    pipeline.start(req).unwrap();
    let outcome = pipeline.finish().unwrap();
    assert_eq!(
        outcome.transcript.final_text.as_deref(),
        Some("Good morning")
    );

    let calls = llm.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].translation,
        Some(TranslationRequest {
            text: "おはよう".to_owned(),
            source_language: Some(Language::parse("ja").unwrap()),
            source_language_candidates: vec![Language::parse("ja").unwrap()],
            target_language: Language::parse("en").unwrap(),
        })
    );

    let llm = RecordingLlm::replying(|_| Ok(vec![Ok(LlmChunk::text("Hello"))]));
    let mut setup = Setup::saying(vec![heard("你好", "zh")]);
    setup.llm = Some(Arc::clone(&llm) as Arc<dyn LlmEngine>);
    let (mut pipeline, _) = setup.build();

    let mut req = request("zh-Hans+en", false);
    req.mode = Some(translate_mode("en"));
    pipeline.start(req).unwrap();
    pipeline.finish().unwrap();
    let calls = llm.calls();
    assert_eq!(
        calls[0].translation,
        Some(TranslationRequest {
            text: "你好".to_owned(),
            source_language: Some(Language::parse("zh-Hans").unwrap()),
            source_language_candidates: vec![
                Language::parse("zh-Hans").unwrap(),
                Language::parse("en").unwrap(),
            ],
            target_language: Language::parse("en").unwrap(),
        })
    );

    let llm = RecordingLlm::replying(|_| Ok(vec![Ok(LlmChunk::text("Bonjour"))]));
    let mut setup = Setup::saying(vec![heard("Hallo", "")]);
    setup.llm = Some(Arc::clone(&llm) as Arc<dyn LlmEngine>);
    let (mut pipeline, _) = setup.build();

    let mut req = request("de+es+ko", false);
    req.mode = Some(translate_mode("fr"));
    pipeline.start(req).unwrap();
    pipeline.finish().unwrap();
    let calls = llm.calls();
    assert_eq!(
        calls[0].translation,
        Some(TranslationRequest {
            text: "Hallo".to_owned(),
            source_language: None,
            source_language_candidates: vec![
                Language::parse("de").unwrap(),
                Language::parse("es").unwrap(),
                Language::parse("ko").unwrap(),
            ],
            target_language: Language::parse("fr").unwrap(),
        })
    );

    let llm = RecordingLlm::replying(|_| Ok(vec![Ok(LlmChunk::text("Summary"))]));
    let mut setup = Setup::saying(vec![heard("Some notes", "en")]);
    setup.llm = Some(Arc::clone(&llm) as Arc<dyn LlmEngine>);
    let (mut pipeline, _) = setup.build();

    let mut req = request("en", false);
    req.mode = Some(ModeRequest::new(
        Mode::with_llm(ModeId::new("summarize"), "Summarize", "Summarize: {text}"),
        PipelineConfig::bundled().unwrap().mode,
    ));
    pipeline.start(req).unwrap();
    pipeline.finish().unwrap();
    assert_eq!(llm.calls()[0].translation, None);
}

#[test]
fn system_translation_error_kinds_propagate_and_preserve_original_text() {
    let cases = [
        (
            "unsupported OS version",
            AppError::system_translation_unsupported_os_version("requires macOS 26"),
            ErrorKind::SystemTranslationUnsupportedOsVersion,
        ),
        (
            "language pack missing",
            AppError::system_translation_language_pack_missing("language pack not installed"),
            ErrorKind::SystemTranslationLanguagePackMissing,
        ),
        (
            "unsupported language",
            AppError::system_translation_unsupported_language("unsupported pair"),
            ErrorKind::SystemTranslationUnsupportedLanguage,
        ),
    ];

    for (label, error, expected_kind) in cases {
        let llm = RecordingLlm::replying(move |_| Err(error.clone()));
        let mut setup = Setup::saying(vec![heard("你好世界", "zh")]);
        setup.llm = Some(Arc::clone(&llm) as Arc<dyn LlmEngine>);
        let (mut pipeline, log) = setup.build();

        let mut req = request("zh", false);
        req.mode = Some(translate_mode("en"));
        pipeline.start(req).unwrap();
        let err = pipeline.finish().expect_err(label);

        assert_eq!(err.kind, expected_kind, "{label}: {err}");
        assert_eq!(pipeline.state(), DictationState::Idle, "{label}");
        let log = log.lock().unwrap();
        assert!(
            log.inserted.is_empty(),
            "{label} must not insert original text"
        );
        assert!(
            matches!(
                log.events.last(),
                Some(PipelineEvent::Failed { error, text, .. })
                    if error.kind == expected_kind && text.as_deref() == Some("你好世界")
            ),
            "{label}: {:?}",
            log.events.last()
        );
    }
}
