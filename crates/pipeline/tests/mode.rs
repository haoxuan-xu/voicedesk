mod support;

use std::sync::Arc;

use dictation_api::LlmEngine;
use dictation_api::fakes::FakeLlmEngine;
use dictation_types::{
    ErrorKind, Language, LlmCaps, LlmChunk, LlmMessage, LlmRole, Mode, ModeId, ModelId,
    OutputTiming, ProviderId, Term, TermId, TermKind, TokenUsage,
};
use pipeline::{
    CorrectionRequest, DictationState, ModeRequest, ModeTuning, PipelineConfig, PipelineEvent,
};
use support::live::{RecordingInjector, live_request};
use support::llm::RecordingLlm;
use support::stepped::{CUT_SAMPLE, SILENCE_SAMPLE, SPEECH_SAMPLE, stepped_pipeline_with};
use support::{Setup, heard, request, wait_until};

fn bundled_config() -> PipelineConfig {
    PipelineConfig::bundled().unwrap()
}

fn mode_request(mode: Mode) -> ModeRequest {
    ModeRequest::new(mode, bundled_config().mode)
}

fn term(id: &str, canonical: &str, language: &str, enabled: bool) -> Term {
    let mut entry = Term::new(
        TermId::new(id),
        canonical,
        TermKind::ProperNoun,
        Language::parse(language).unwrap(),
    )
    .unwrap();
    entry.enabled = enabled;
    entry
}

#[test]
fn mode_renders_template_variables_and_uses_streamed_llm_output() {
    let usage = TokenUsage::new(42, 17);
    let llm = RecordingLlm::replying(move |_| {
        Ok(vec![
            Ok(LlmChunk {
                delta: "  我們用 VoiceDeck ".to_owned(),
                is_final: false,
                usage: None,
                truncated: false,
            }),
            Ok(LlmChunk {
                delta: "開會 \n".to_owned(),
                is_final: true,
                usage: Some(usage),
                truncated: false,
            }),
        ])
    });
    let mut setup = Setup::saying(vec![heard(
        "Uh, bonjour {target_language} VoiceDeck meeting",
        "en",
    )]);
    setup.llm = Some(Arc::clone(&llm) as Arc<dyn LlmEngine>);
    let (mut pipeline, log) = setup.build();

    let mut mode = Mode::with_llm(
        ModeId::new("translate"),
        "Translate",
        "Langs={languages} Target={target_language} Terms=[{terms}] Ctx=({scene}|{selected}|{clipboard}) Extra={tone_2}\nInput: {text}",
    );
    mode.target_language = Some(Language::parse("zh-Hant-TW").unwrap());
    let mut mode_req = mode_request(mode);
    mode_req.model_id = Some(ModelId::new("translator-v1"));

    let mut req = request("fr+en+ja", true);
    req.terms = vec![
        term("1", "VoiceDeck", "en", true),
        term("2", "DisabledWord", "en", false),
        term("3", "VoiceDeck", "fr", true),
        term("4", "Kyoto", "en", true).with_aliases(["きょうと"]),
    ];
    req.mode = Some(mode_req);
    pipeline.start(req).unwrap();
    let outcome = pipeline.finish().unwrap();

    assert!(outcome.mode_applied);
    assert!(!outcome.corrected);
    assert_eq!(
        outcome.transcript.final_text.as_deref(),
        Some("我們用 VoiceDeck 開會")
    );
    assert_eq!(outcome.transcript.token_usage, Some(usage));
    let log = log.lock().unwrap();
    assert_eq!(log.inserted[0].0, "我們用 VoiceDeck 開會");
    assert!(log.events.iter().any(|event| {
        matches!(
            event,
            PipelineEvent::LlmProcessing {
                mode: Some(mode),
                ..
            } if mode.as_str() == "translate"
        )
    }));
    assert!(matches!(
        log.events.last(),
        Some(PipelineEvent::Completed { outcome }) if outcome.mode_applied && !outcome.corrected
    ));

    let calls = llm.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].model_id, Some(ModelId::new("translator-v1")));
    assert_eq!(
        calls[0].messages,
        vec![LlmMessage {
            role: LlmRole::User,
            content: "Langs=fr, en, ja Target=zh-Hant-TW Terms=[VoiceDeck, Kyoto (きょうと)] Ctx=(||) Extra={tone_2}\nInput: Bonjour {target_language} VoiceDeck meeting".to_owned(),
        }]
    );
}

#[test]
fn mode_without_text_placeholder_sends_system_and_user_messages_without_change_ratio_limit() {
    let translated = "明日の午後に東京駅で待ち合わせをして、プロジェクトの詳細を確認しましょう。";
    let llm = RecordingLlm::replying(move |_| Ok(vec![Ok(LlmChunk::text(translated))]));
    let mut setup = Setup::saying(vec![heard("See you tomorrow", "en")]);
    setup.llm = Some(Arc::clone(&llm) as Arc<dyn LlmEngine>);
    let (mut pipeline, log) = setup.build();

    let mut mode = Mode::with_llm(
        ModeId::new("translate-sys"),
        "Translate",
        "Translate from {languages} to {target_language}. Glossary: {terms}",
    );
    mode.target_language = Some(Language::parse("ja").unwrap());
    let mut req = request("en", true);
    req.mode = Some(mode_request(mode));
    pipeline.start(req).unwrap();
    let outcome = pipeline.finish().unwrap();

    assert!(outcome.mode_applied);
    assert!(!outcome.corrected);
    assert_eq!(outcome.transcript.final_text.as_deref(), Some(translated));
    assert_eq!(log.lock().unwrap().inserted[0].0, translated);

    let calls = llm.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].messages,
        vec![
            LlmMessage::system("Translate from en to ja. Glossary: "),
            LlmMessage::user("See you tomorrow"),
        ]
    );

    let llm = RecordingLlm::replying(|_| Ok(vec![Ok(LlmChunk::text("Rewritten output"))]));
    let mut setup = Setup::saying(vec![heard("Draft note", "en")]);
    setup.llm = Some(Arc::clone(&llm) as Arc<dyn LlmEngine>);
    let (mut pipeline, _) = setup.build();
    let mut req = request("en", true);
    req.mode = Some(mode_request(Mode::with_llm(
        ModeId::new("open"),
        "Open",
        "Target=[{target_language}] Text={text}",
    )));
    pipeline.start(req).unwrap();
    let outcome = pipeline.finish().unwrap();
    assert!(outcome.mode_applied);
    assert_eq!(
        llm.calls()[0].messages,
        vec![LlmMessage::user("Target=[] Text=Draft note")]
    );
}

#[test]
fn mode_with_llm_skips_correction_while_plain_mode_allows_correction() {
    let config = bundled_config();

    let llm = RecordingLlm::replying(|_| Ok(vec![Ok(LlmChunk::text("Bonjour"))]));
    let mut setup = Setup::saying(vec![heard("Hello there", "en")]);
    setup.llm = Some(Arc::clone(&llm) as Arc<dyn LlmEngine>);
    let (mut pipeline, _) = setup.build();
    let mut req = request("en", true);
    req.correction = Some(CorrectionRequest::new(
        "Fix typos only.",
        config.correction.clone(),
    ));
    req.mode = Some(mode_request(Mode::with_llm(
        ModeId::new("translate"),
        "Translate",
        "Translate: {text}",
    )));
    pipeline.start(req).unwrap();
    let outcome = pipeline.finish().unwrap();
    assert!(outcome.mode_applied);
    assert!(!outcome.corrected);
    assert_eq!(llm.calls().len(), 1);
    assert_eq!(
        llm.calls()[0].messages,
        vec![LlmMessage::user("Translate: Hello there")]
    );

    let llm = RecordingLlm::replying(|_| Ok(vec![Ok(LlmChunk::text("Should not run"))]));
    let mut setup = Setup::saying(vec![heard("Hello there", "en")]);
    setup.llm = Some(Arc::clone(&llm) as Arc<dyn LlmEngine>);
    let (mut pipeline, _) = setup.build();
    let mut mode = Mode::with_llm(ModeId::new("short"), "Short", "Translate: {text}");
    mode.llm.as_mut().unwrap().skip_under_chars = Some(50);
    let mut req = request("en", true);
    req.correction = Some(CorrectionRequest::new(
        "Fix typos only.",
        config.correction.clone(),
    ));
    req.mode = Some(mode_request(mode));
    pipeline.start(req).unwrap();
    let outcome = pipeline.finish().unwrap();
    assert!(!outcome.mode_applied);
    assert!(!outcome.corrected);
    assert!(llm.calls().is_empty());
    assert_eq!(
        outcome.transcript.final_text.as_deref(),
        Some("Hello there")
    );

    let fake_llm = Arc::new(FakeLlmEngine::new(
        ProviderId::new("fake-llm"),
        LlmCaps::new(true, true),
        vec!["We meet at 3 pm".to_owned()],
    ));
    let mut setup = Setup::saying(vec![heard("We meet at three pm", "en")]);
    setup.llm = Some(fake_llm);
    let (mut pipeline, _) = setup.build();
    let mut req = request("en", true);
    req.correction = Some(CorrectionRequest::new("Fix typos only.", config.correction));
    req.mode = Some(mode_request(Mode::without_llm(
        ModeId::new("plain"),
        "Plain",
    )));
    pipeline.start(req).unwrap();
    let outcome = pipeline.finish().unwrap();
    assert!(!outcome.mode_applied);
    assert!(outcome.corrected);
    assert_eq!(
        outcome.transcript.final_text.as_deref(),
        Some("We meet at 3 pm")
    );
}

#[test]
fn non_at_the_end_output_timings_skip_mode_step() {
    let config = bundled_config();
    let translate = || {
        mode_request(Mode::with_llm(
            ModeId::new("translate"),
            "Translate",
            "Translate: {text}",
        ))
    };

    let llm = RecordingLlm::replying(|_| Ok(vec![Ok(LlmChunk::text("Translated"))]));
    let mut setup = Setup::saying(vec![heard("Uh, hello", "en"), heard("world.", "en")]);
    setup.streaming = true;
    setup.llm = Some(Arc::clone(&llm) as Arc<dyn LlmEngine>);
    let (mut pipeline, log) = setup.build();
    let mut req = request("en", true);
    req.output = OutputTiming::WhileSpeaking;
    req.correction = Some(CorrectionRequest::new(
        "Fix typos.",
        config.correction.clone(),
    ));
    req.mode = Some(translate());
    pipeline.start(req).unwrap();
    wait_until(|| log.lock().unwrap().inserted.len() == 2);
    let outcome = pipeline.finish().unwrap();
    assert!(!outcome.mode_applied);
    assert!(!outcome.corrected);
    assert!(llm.calls().is_empty());
    assert_eq!(
        outcome.transcript.final_text.as_deref(),
        Some("Hello world.")
    );

    let llm = RecordingLlm::replying(|_| Ok(vec![Ok(LlmChunk::text("Translated"))]));
    let mut setup = Setup::saying(vec![heard("Single phrase", "en")]);
    setup.llm = Some(Arc::clone(&llm) as Arc<dyn LlmEngine>);
    let (mut pipeline, log) = setup.build();
    let mut req = request("en", true);
    req.output = OutputTiming::WhileSpeaking;
    req.mode = Some(translate());
    pipeline.start(req).unwrap();
    let outcome = pipeline.finish().unwrap();
    assert!(!outcome.mode_applied);
    assert!(llm.calls().is_empty());
    assert_eq!(log.lock().unwrap().inserted[0].0, "Single phrase");

    let llm = RecordingLlm::replying(|_| Ok(vec![Ok(LlmChunk::text("Translated"))]));
    let (injector, state) = RecordingInjector::new();
    let mut h = stepped_pipeline_with(
        vec![
            (heard("Uh, we meet", "en"), None),
            (heard("at noon.", "en"), None),
        ],
        injector,
        Some(Arc::clone(&llm) as Arc<dyn LlmEngine>),
        true,
    );
    let mut req = live_request("en", true);
    req.correction = Some(CorrectionRequest::new("Fix typos.", config.correction));
    req.mode = Some(translate());
    h.pipeline.start(req).unwrap();
    h.audio.send(vec![CUT_SAMPLE; 16]).unwrap();
    wait_until(|| state.lock().unwrap().replace_calls.len() == 1);
    h.audio.send(vec![SPEECH_SAMPLE; 16]).unwrap();
    h.audio.send(vec![SILENCE_SAMPLE; 16]).unwrap();
    wait_until(|| state.lock().unwrap().replace_calls.len() == 2);
    let outcome = h.pipeline.finish().unwrap();
    assert!(!outcome.mode_applied);
    assert!(!outcome.corrected);
    assert!(llm.calls().is_empty());
    assert_eq!(state.lock().unwrap().screen, "We meet at noon.");
}

#[test]
fn mode_respects_skip_under_chars_empty_speech_and_validation() {
    for (threshold, expected_applied, expected_text) in
        [(4, false, "你好吗"), (3, true, "How are you?")]
    {
        let llm = RecordingLlm::replying(|_| Ok(vec![Ok(LlmChunk::text("How are you?"))]));
        let mut setup = Setup::saying(vec![heard("你好吗", "zh")]);
        setup.llm = Some(Arc::clone(&llm) as Arc<dyn LlmEngine>);
        let (mut pipeline, _) = setup.build();
        let mut mode = Mode::with_llm(ModeId::new("tr"), "Translate", "Translate: {text}");
        mode.llm.as_mut().unwrap().skip_under_chars = Some(threshold);
        let mut req = request("zh", true);
        req.mode = Some(mode_request(mode));
        pipeline.start(req).unwrap();
        let outcome = pipeline.finish().unwrap();
        assert_eq!(outcome.mode_applied, expected_applied);
        assert_eq!(
            outcome.transcript.final_text.as_deref(),
            Some(expected_text)
        );
        assert_eq!(llm.calls().len(), usize::from(expected_applied));
    }

    let (mut pipeline, log) = Setup::saying(vec![heard("uh", "en")]).build();
    let mut req = request("en", true);
    req.mode = Some(mode_request(Mode::with_llm(
        ModeId::new("tr"),
        "Translate",
        "Translate: {text}",
    )));
    pipeline.start(req).unwrap();
    let outcome = pipeline.finish().unwrap();
    assert!(!outcome.mode_applied);
    assert_eq!(outcome.transcript.final_text.as_deref(), Some(""));
    assert_eq!(outcome.insert, None);
    assert!(log.lock().unwrap().inserted.is_empty());

    let bad_requests = [
        mode_request(Mode::with_llm(ModeId::new(""), "Translate", "{text}")),
        mode_request(Mode::with_llm(ModeId::new("tr"), "   ", "{text}")),
        mode_request(Mode::with_llm(ModeId::new("tr"), "Translate", "   ")),
        ModeRequest::new(
            Mode::with_llm(ModeId::new("tr"), "Translate", "{text}"),
            ModeTuning {
                timeout_ms: 0,
                stream_idle_timeout_ms: 1000,
                stream_max_duration_ms: 2000,
                max_chunk_chars: 220,
            },
        ),
    ];
    for bad in bad_requests {
        let (mut pipeline, _) = Setup::saying(vec![heard("Hello", "en")]).build();
        let mut req = request("en", true);
        req.mode = Some(bad);
        let err = pipeline.start(req).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Validation);
        assert_eq!(pipeline.state(), DictationState::Idle);
    }

    let llm = RecordingLlm::replying(|_| Ok(vec![Ok(LlmChunk::text("Unused"))]));
    let mut setup = Setup::saying(vec![heard("Hello", "en")]);
    setup.llm = Some(Arc::clone(&llm) as Arc<dyn LlmEngine>);
    let (mut pipeline, log) = setup.build();
    let mut req = request("en", true);
    req.mode = Some(mode_request(Mode::with_llm(
        ModeId::new("blank-rendered"),
        "Blank",
        "{target_language}",
    )));
    pipeline.start(req).unwrap();
    let err = pipeline.finish().unwrap_err();
    assert_eq!(err.kind, ErrorKind::Validation);
    assert!(llm.calls().is_empty());
    assert!(log.lock().unwrap().inserted.is_empty());
    assert!(matches!(
        log.lock().unwrap().events.last(),
        Some(PipelineEvent::Failed { error, text, .. })
            if error.kind == ErrorKind::Validation && text.as_deref() == Some("Hello")
    ));
}

#[test]
fn mode_prompt_includes_dictionary_terms_via_configured_template_or_placeholder() {
    let product: serde_json::Value =
        serde_json::from_str(include_str!("../../../product.conf.json")).unwrap();
    let initial = &product["app"]["initialSettings"];
    let translation_prompt = initial["translationPrompt"].as_str().unwrap();
    let translation_dict_template = initial["translationDictionaryTemplate"]
        .as_str()
        .expect("product.conf.json must define translationDictionaryTemplate");

    let terms = vec![
        term("1", "VoiceDeck", "en", true).with_aliases(["赛索", "say so"]),
        term("2", "Ignored", "en", false),
        term("3", "PostgreSQL", "en", true),
    ];

    let llm = RecordingLlm::replying(|_| {
        Ok(vec![Ok(LlmChunk::text(
            "Today we use VoiceDeck to inspect PostgreSQL logs.",
        ))])
    });
    let mut setup = Setup::saying(vec![heard("今天我们用赛索查看PostgreSQL日志。", "zh")]);
    setup.llm = Some(Arc::clone(&llm) as Arc<dyn LlmEngine>);
    let (mut pipeline, _) = setup.build();
    let mut mode = Mode::with_llm(ModeId::new("translate"), "Translate", translation_prompt);
    mode.target_language = Some(Language::parse("en").unwrap());
    let mut req = request("zh", true);
    req.terms = terms.clone();
    req.mode = Some(mode_request(mode).with_dictionary_template(translation_dict_template));
    pipeline.start(req).unwrap();
    let outcome = pipeline.finish().unwrap();
    assert!(outcome.mode_applied);

    let expected_suffix =
        translation_dict_template.replace("{terms}", "VoiceDeck (赛索, say so), PostgreSQL");
    let expected_system = format!(
        "{}\n\n{expected_suffix}",
        translation_prompt.replace("{target_language}", "en")
    );
    assert_eq!(
        llm.calls()[0].messages,
        vec![
            LlmMessage::system(expected_system),
            LlmMessage::user("今天我们用VoiceDeck查看PostgreSQL日志。"),
        ]
    );

    let llm = RecordingLlm::replying(|_| Ok(vec![Ok(LlmChunk::text("Hello"))]));
    let mut setup = Setup::saying(vec![heard("你好", "zh")]);
    setup.llm = Some(Arc::clone(&llm) as Arc<dyn LlmEngine>);
    let (mut pipeline, _) = setup.build();
    let mut mode = Mode::with_llm(ModeId::new("translate"), "Translate", translation_prompt);
    mode.target_language = Some(Language::parse("en").unwrap());
    let mut req = request("zh", true);
    req.terms = vec![term("off", "Ignored", "en", false)];
    req.mode = Some(mode_request(mode).with_dictionary_template(translation_dict_template));
    pipeline.start(req).unwrap();
    let outcome = pipeline.finish().unwrap();
    assert!(outcome.mode_applied);
    assert_eq!(
        llm.calls()[0].messages,
        vec![
            LlmMessage::system(translation_prompt.replace("{target_language}", "en")),
            LlmMessage::user("你好"),
        ]
    );

    let llm = RecordingLlm::replying(|_| Ok(vec![Ok(LlmChunk::text("Hello"))]));
    let mut setup = Setup::saying(vec![heard("你好", "zh")]);
    setup.llm = Some(Arc::clone(&llm) as Arc<dyn LlmEngine>);
    let (mut pipeline, _) = setup.build();
    let mut mode = Mode::with_llm(ModeId::new("translate"), "Translate", translation_prompt);
    mode.target_language = Some(Language::parse("en").unwrap());
    let mut req = request("zh", true);
    req.terms = terms.clone();
    req.mode = Some(mode_request(mode));
    pipeline.start(req).unwrap();
    let outcome = pipeline.finish().unwrap();
    assert!(outcome.mode_applied);
    assert_eq!(
        llm.calls()[0].messages,
        vec![
            LlmMessage::system(translation_prompt.replace("{target_language}", "en")),
            LlmMessage::user("你好"),
        ]
    );

    let llm = RecordingLlm::replying(|_| Ok(vec![Ok(LlmChunk::text("Translated"))]));
    let mut setup = Setup::saying(vec![heard("Hello", "en")]);
    setup.llm = Some(Arc::clone(&llm) as Arc<dyn LlmEngine>);
    let (mut pipeline, _) = setup.build();
    let mode = Mode::with_llm(
        ModeId::new("explicit"),
        "Explicit",
        "Translate [{terms}]: {text}",
    );
    let mut req = request("en", true);
    req.terms = terms.clone();
    req.mode = Some(mode_request(mode).with_dictionary_template("Should not append: {terms}"));
    pipeline.start(req).unwrap();
    let outcome = pipeline.finish().unwrap();
    assert!(outcome.mode_applied);
    assert_eq!(
        llm.calls()[0].messages,
        vec![LlmMessage::user(
            "Translate [VoiceDeck (赛索, say so), PostgreSQL]: Hello"
        )]
    );

    let llm = RecordingLlm::replying(|_| Ok(vec![Ok(LlmChunk::text("Translated"))]));
    let mut setup = Setup::saying(vec![heard("Mention {terms} literally", "en")]);
    setup.llm = Some(Arc::clone(&llm) as Arc<dyn LlmEngine>);
    let (mut pipeline, _) = setup.build();
    let mode = Mode::with_llm(ModeId::new("inline"), "Inline", "Translate: {text}");
    let mut req = request("en", true);
    req.terms = terms;
    req.mode = Some(mode_request(mode).with_dictionary_template("Glossary: {terms}"));
    pipeline.start(req).unwrap();
    let outcome = pipeline.finish().unwrap();
    assert!(outcome.mode_applied);
    assert_eq!(
        llm.calls()[0].messages,
        vec![LlmMessage::user(
            "Translate: Mention {terms} literally\n\nGlossary: VoiceDeck (赛索, say so), PostgreSQL"
        )]
    );

    let (mut pipeline, _) = Setup::saying(vec![heard("Hello", "en")]).build();
    let mut req = request("en", true);
    req.mode = Some(
        mode_request(Mode::with_llm(
            ModeId::new("bad"),
            "Bad",
            "Translate: {text}",
        ))
        .with_dictionary_template("Dictionary without slot"),
    );
    let err = pipeline.start(req).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Validation);
    assert_eq!(pipeline.state(), DictationState::Idle);
}

#[test]
fn target_language_label_overrides_bare_tag_when_supplied_by_catalog() {
    let llm = RecordingLlm::replying(|_| Ok(vec![Ok(LlmChunk::text("Translated"))]));
    let mut setup = Setup::saying(vec![heard("Good morning", "en")]);
    setup.llm = Some(Arc::clone(&llm) as Arc<dyn LlmEngine>);
    let (mut pipeline, _) = setup.build();
    let mut mode = Mode::with_llm(ModeId::new("tr"), "Translate", "Into {target_language}.");
    mode.target_language = Some(Language::parse("ja").unwrap());
    let mut req = request("en", true);
    req.mode = Some(mode_request(mode).with_target_language_label("Japanese (ja)"));
    pipeline.start(req).unwrap();
    let outcome = pipeline.finish().unwrap();
    assert!(outcome.mode_applied);
    assert_eq!(
        llm.calls()[0].messages,
        vec![
            LlmMessage::system("Into Japanese (ja)."),
            LlmMessage::user("Good morning"),
        ]
    );
}
