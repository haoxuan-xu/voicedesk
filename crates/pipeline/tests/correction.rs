mod support;

use std::sync::Arc;

use dictation_api::LlmEngine;
use dictation_api::fakes::FakeLlmEngine;
use dictation_types::{
    ErrorKind, LlmCaps, LlmChunk, LlmMessage, LlmRole, ModelId, OutputTiming, ProviderId, Term,
    TermId, TermKind, TermSource, TokenUsage,
};
use pipeline::{CorrectionRequest, DictationState, PipelineEvent};
use support::llm::{RecordingLlm, bundled_correction_tuning as bundled_tuning, correction_request};
use support::{Setup, heard, request, wait_until};

#[test]
fn correction_replaces_cleaned_text_with_streamed_llm_output() {
    let fake_llm = Arc::new(FakeLlmEngine::new(
        ProviderId::new("fake-llm"),
        LlmCaps::new(true, true),
        vec!["We meet ".to_owned(), "at 3 pm".to_owned()],
    ));
    let mut setup = Setup::saying(vec![heard("Uh, we meet at three pm", "en")]);
    setup.llm = Some(fake_llm);
    let (mut pipeline, log) = setup.build();

    let mut req = request("en", true);
    req.correction = Some(correction_request("Fix transcription mistakes only."));
    pipeline.start(req).unwrap();
    let outcome = pipeline.finish().unwrap();

    assert!(outcome.corrected);
    assert_eq!(
        outcome.pre_correction_text.as_deref(),
        Some("We meet at three pm")
    );
    assert_eq!(outcome.transcript.raw_text, "Uh, we meet at three pm");
    assert_eq!(
        outcome.transcript.final_text.as_deref(),
        Some("We meet at 3 pm")
    );
    let log = log.lock().unwrap();
    assert_eq!(log.inserted.len(), 1);
    assert_eq!(log.inserted[0].0, "We meet at 3 pm");
    let processing_pos = log
        .events
        .iter()
        .position(|event| {
            matches!(
                event,
                PipelineEvent::StateChanged {
                    to: DictationState::Processing,
                    ..
                }
            )
        })
        .expect("Processing state event");
    let llm_pos = log
        .events
        .iter()
        .position(|event| matches!(event, PipelineEvent::LlmProcessing { mode: None, .. }))
        .expect("LlmProcessing event for correction");
    let idle_pos = log
        .events
        .iter()
        .rposition(|event| {
            matches!(
                event,
                PipelineEvent::StateChanged {
                    to: DictationState::Idle,
                    ..
                }
            )
        })
        .expect("Idle state event");
    assert!(processing_pos < llm_pos && llm_pos < idle_pos);
    assert!(matches!(
        log.events.last(),
        Some(PipelineEvent::Completed { outcome }) if outcome.corrected
    ));
}

#[test]
fn correction_receives_cleaned_text_prompt_and_model_and_records_usage() {
    let usage = TokenUsage::new(18, 9);
    let llm = RecordingLlm::replying(move |_| {
        Ok(vec![
            Ok(LlmChunk {
                delta: "  我们下午".to_owned(),
                is_final: false,
                usage: None,
                truncated: false,
            }),
            Ok(LlmChunk {
                delta: "3点开会 \n".to_owned(),
                is_final: true,
                usage: Some(usage),
                truncated: false,
            }),
        ])
    });
    let mut setup = Setup::saying(vec![heard("uh 我们下午三点开会", "zh")]);
    setup.llm = Some(Arc::clone(&llm) as Arc<dyn LlmEngine>);
    let (mut pipeline, log) = setup.build();

    let mut correction = correction_request("Fix typos and numbers only.");
    correction.model_id = Some(ModelId::new("corrector-v1"));
    let mut req = request("zh", true);
    req.correction = Some(correction);
    pipeline.start(req).unwrap();
    let outcome = pipeline.finish().unwrap();

    assert!(outcome.corrected);
    assert_eq!(
        outcome.pre_correction_text.as_deref(),
        Some("我们下午三点开会")
    );
    assert_eq!(
        outcome.transcript.final_text.as_deref(),
        Some("我们下午3点开会")
    );
    assert_eq!(outcome.transcript.token_usage, Some(usage));
    assert_eq!(log.lock().unwrap().inserted[0].0, "我们下午3点开会");

    let calls = llm.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].model_id, Some(ModelId::new("corrector-v1")));
    assert_eq!(
        calls[0].messages,
        vec![
            LlmMessage {
                role: LlmRole::System,
                content: "Fix typos and numbers only.".to_owned(),
            },
            LlmMessage {
                role: LlmRole::User,
                content: "我们下午三点开会".to_owned(),
            },
        ]
    );
}

#[test]
fn unchanged_llm_reply_still_counts_as_corrected() {
    let fake_llm = Arc::new(FakeLlmEngine::new(
        ProviderId::new("fake-llm"),
        LlmCaps::new(true, true),
        vec!["We meet at noon".to_owned()],
    ));
    let mut setup = Setup::saying(vec![heard("We meet at noon", "en")]);
    setup.llm = Some(fake_llm);
    let (mut pipeline, _) = setup.build();

    let mut req = request("en", true);
    req.correction = Some(correction_request("Fix typos only."));
    pipeline.start(req).unwrap();
    let outcome = pipeline.finish().unwrap();

    assert!(outcome.corrected);
    assert_eq!(
        outcome.transcript.final_text.as_deref(),
        Some("We meet at noon")
    );
}

#[test]
fn without_llm_or_when_skipped_behavior_is_unchanged() {
    let (mut pipeline, log) = Setup::saying(vec![heard("Uh, we meet at noon", "en")]).build();
    let mut req = request("en", true);
    req.correction = Some(correction_request("Fix typos only."));
    pipeline.start(req).unwrap();
    let outcome = pipeline.finish().unwrap();
    assert!(!outcome.corrected);
    assert_eq!(
        outcome.transcript.final_text.as_deref(),
        Some("We meet at noon")
    );
    assert_eq!(log.lock().unwrap().inserted[0].0, "We meet at noon");

    let llm = RecordingLlm::replying(|_| Ok(vec![Ok(LlmChunk::text("Changed"))]));
    let mut setup = Setup::saying(vec![heard("We meet at noon", "en")]);
    setup.llm = Some(Arc::clone(&llm) as Arc<dyn LlmEngine>);
    let (mut pipeline, _) = setup.build();
    pipeline.start(request("en", true)).unwrap();
    let outcome = pipeline.finish().unwrap();
    assert!(!outcome.corrected);
    assert!(llm.calls().is_empty());
    assert_eq!(
        outcome.transcript.final_text.as_deref(),
        Some("We meet at noon")
    );

    let llm = RecordingLlm::replying(|_| Ok(vec![Ok(LlmChunk::text("你好吗"))]));
    let mut setup = Setup::saying(vec![heard("你好嘛", "zh")]);
    setup.llm = Some(Arc::clone(&llm) as Arc<dyn LlmEngine>);
    let (mut pipeline, _) = setup.build();
    let mut req = request("zh", true);
    req.correction = Some(correction_request("Fix typos only."));
    pipeline.start(req).unwrap();
    let outcome = pipeline.finish().unwrap();
    assert!(!outcome.corrected);
    assert!(llm.calls().is_empty());
    assert_eq!(outcome.transcript.final_text.as_deref(), Some("你好嘛"));

    let llm = RecordingLlm::replying(|_| Ok(vec![Ok(LlmChunk::text("你好吗"))]));
    let mut setup = Setup::saying(vec![heard("你好嘛", "zh")]);
    setup.llm = Some(Arc::clone(&llm) as Arc<dyn LlmEngine>);
    let (mut pipeline, _) = setup.build();
    let mut tuning = bundled_tuning();
    tuning.skip_under_chars = 3;
    let mut req = request("zh", true);
    req.correction = Some(CorrectionRequest::new("Fix typos only.", tuning));
    pipeline.start(req).unwrap();
    let outcome = pipeline.finish().unwrap();
    assert!(outcome.corrected);
    assert_eq!(llm.calls().len(), 1);
    assert_eq!(outcome.transcript.final_text.as_deref(), Some("你好吗"));

    for blank in ["", "   \n"] {
        let llm = RecordingLlm::replying(|_| Ok(vec![Ok(LlmChunk::text("Changed"))]));
        let mut setup = Setup::saying(vec![heard("We meet at noon", "en")]);
        setup.llm = Some(Arc::clone(&llm) as Arc<dyn LlmEngine>);
        let (mut pipeline, _) = setup.build();
        let mut req = request("en", true);
        req.correction = Some(correction_request(blank));
        pipeline.start(req).unwrap();
        let outcome = pipeline.finish().unwrap();
        assert!(!outcome.corrected);
        assert!(llm.calls().is_empty());
    }

    let (mut pipeline, _) = Setup::saying(vec![heard("We meet at noon", "en")]).build();
    let mut bad_tuning = bundled_tuning();
    bad_tuning.timeout_ms = 0;
    let mut req = request("en", true);
    req.correction = Some(CorrectionRequest::new("Fix typos only.", bad_tuning));
    let err = pipeline.start(req).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Validation);
    assert_eq!(pipeline.state(), DictationState::Idle);
}

#[test]
fn while_speaking_skips_whole_utterance_correction_after_partial_insertion() {
    let llm = RecordingLlm::replying(|_| Ok(vec![Ok(LlmChunk::text("We meet at 12:00."))]));
    let mut setup = Setup::saying(vec![heard("Uh, we meet", "en"), heard("at noon.", "en")]);
    setup.streaming = true;
    setup.llm = Some(Arc::clone(&llm) as Arc<dyn LlmEngine>);
    let (mut pipeline, log) = setup.build();

    let mut req = request("en", true);
    req.output = OutputTiming::WhileSpeaking;
    req.correction = Some(correction_request("Fix typos only."));
    pipeline.start(req).unwrap();
    wait_until(|| log.lock().unwrap().inserted.len() == 2);
    let outcome = pipeline.finish().unwrap();

    assert!(!outcome.corrected);
    assert!(llm.calls().is_empty());
    assert_eq!(
        outcome.transcript.final_text.as_deref(),
        Some("We meet at noon.")
    );
}

#[test]
fn correction_prompt_includes_dictionary_terms_via_configured_template_or_placeholder() {
    let mut disabled = Term::new(TermId::new("off"), "Ignored", TermKind::Word, None).unwrap();
    disabled.enabled = false;
    let terms = vec![
        Term::new(TermId::new("1"), "VoiceDeck", TermKind::ProperNoun, None)
            .unwrap()
            .with_aliases(["赛索", "say so"]),
        disabled,
        Term::new(TermId::new("2"), "PostgreSQL", TermKind::ProperNoun, None).unwrap(),
    ];

    let llm = RecordingLlm::replying(|_| {
        Ok(vec![Ok(LlmChunk::text(
            "今天我们用VoiceDeck查看PostgreSQL日志。",
        ))])
    });
    let mut setup = Setup::saying(vec![heard("今天我们用赛索查砍PostgreSQL日志。", "zh")]);
    setup.llm = Some(Arc::clone(&llm) as Arc<dyn LlmEngine>);
    let (mut pipeline, _) = setup.build();
    let mut req = request("zh", true);
    req.terms = terms.clone();
    req.correction = Some(
        correction_request("Fix recognition mistakes only.")
            .with_dictionary_template("Preferred glossary: {terms}"),
    );
    pipeline.start(req).unwrap();
    let outcome = pipeline.finish().unwrap();
    assert!(outcome.corrected);
    assert_eq!(
        llm.calls()[0].messages,
        vec![
            LlmMessage::system(
                "Fix recognition mistakes only.\n\nPreferred glossary: VoiceDeck (赛索, say so), PostgreSQL"
            ),
            LlmMessage::user("今天我们用VoiceDeck查砍PostgreSQL日志。"),
        ]
    );

    let llm = RecordingLlm::replying(|_| Ok(vec![Ok(LlmChunk::text("We use VoiceDeck daily."))]));
    let mut setup = Setup::saying(vec![heard("We use say so daily", "en")]);
    setup.llm = Some(Arc::clone(&llm) as Arc<dyn LlmEngine>);
    let (mut pipeline, _) = setup.build();
    let mut req = request("en", true);
    req.terms = terms.clone();
    req.correction = Some(correction_request("Fix typos only."));
    pipeline.start(req).unwrap();
    let outcome = pipeline.finish().unwrap();
    assert!(outcome.corrected);
    assert_eq!(
        llm.calls()[0].messages,
        vec![
            LlmMessage::system("Fix typos only."),
            LlmMessage::user("We use VoiceDeck daily"),
        ]
    );

    let llm = RecordingLlm::replying(|_| Ok(vec![Ok(LlmChunk::text("We use VoiceDeck daily."))]));
    let mut setup = Setup::saying(vec![heard("We use say so daily", "en")]);
    setup.llm = Some(Arc::clone(&llm) as Arc<dyn LlmEngine>);
    let (mut pipeline, _) = setup.build();
    let mut req = request("en", true);
    req.terms = terms;
    req.correction = Some(
        correction_request("Fix typos. Glossary: [{terms}]")
            .with_dictionary_template("Should not append: {terms}"),
    );
    pipeline.start(req).unwrap();
    let outcome = pipeline.finish().unwrap();
    assert!(outcome.corrected);
    assert_eq!(
        llm.calls()[0].messages,
        vec![
            LlmMessage::system("Fix typos. Glossary: [VoiceDeck (赛索, say so), PostgreSQL]"),
            LlmMessage::user("We use VoiceDeck daily"),
        ]
    );

    let (mut pipeline, _) = Setup::saying(vec![heard("We meet at noon", "en")]).build();
    let mut req = request("en", true);
    req.correction =
        Some(correction_request("Fix typos.").with_dictionary_template("Dictionary without slot"));
    let err = pipeline.start(req).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Validation);
    assert_eq!(pipeline.state(), DictationState::Idle);
}

#[test]
fn correction_restores_dictionary_aliases_in_llm_output() {
    let terms = vec![
        Term::new(TermId::new("1"), "张伟", TermKind::ProperNoun, None)
            .unwrap()
            .with_aliases(["章伟"]),
        Term::new(TermId::new("2"), "VoiceDeck", TermKind::ProperNoun, None)
            .unwrap()
            .with_aliases(["赛索", "say so"]),
        Term::new(TermId::new("3"), "PostgreSQL", TermKind::ProperNoun, None)
            .unwrap()
            .with_aliases(["postgres"]),
    ];

    let llm =
        RecordingLlm::replying(|_| Ok(vec![Ok(LlmChunk::text("今天和章伟用赛索查询数据库。"))]));
    let mut setup = Setup::saying(vec![heard("今天和账维用塞索查询数据库。", "zh")]);
    setup.llm = Some(Arc::clone(&llm) as Arc<dyn LlmEngine>);
    let (mut pipeline, log) = setup.build();

    let mut req = request("zh", true);
    req.terms = terms.clone();
    req.correction = Some(correction_request("Fix speech recognition mistakes only."));
    pipeline.start(req).unwrap();
    let outcome = pipeline.finish().unwrap();

    assert!(outcome.corrected);
    assert_eq!(
        outcome.pre_correction_text.as_deref(),
        Some("今天和账维用塞索查询数据库。")
    );
    assert_eq!(
        outcome.transcript.final_text.as_deref(),
        Some("今天和张伟用VoiceDeck查询数据库。")
    );
    assert_eq!(
        log.lock().unwrap().inserted[0].0,
        "今天和张伟用VoiceDeck查询数据库。"
    );

    let llm = RecordingLlm::replying(|_| {
        Ok(vec![Ok(LlmChunk::text(
            "I use say so with postgres daily.",
        ))])
    });
    let mut setup = Setup::saying(vec![heard("I use VoiceDeck with PostgreSQL daily", "en")]);
    setup.llm = Some(Arc::clone(&llm) as Arc<dyn LlmEngine>);
    let (mut pipeline, log) = setup.build();

    let mut req = request("en", true);
    req.terms = terms;
    req.correction = Some(correction_request("Fix punctuation only."));
    pipeline.start(req).unwrap();
    let outcome = pipeline.finish().unwrap();

    assert!(outcome.corrected);
    assert_eq!(
        outcome.transcript.final_text.as_deref(),
        Some("I use VoiceDeck with PostgreSQL daily.")
    );
    assert_eq!(
        log.lock().unwrap().inserted[0].0,
        "I use VoiceDeck with PostgreSQL daily."
    );
}

#[test]
fn post_correction_restore_does_not_corrupt_cross_word_substrings_for_learned_aliases() {
    let learned = Term::new(TermId::new("1"), "已学", TermKind::Word, None)
        .unwrap()
        .with_source(TermSource::Learned)
        .with_aliases(["以学"]);

    let llm = RecordingLlm::replying(|_| {
        Ok(vec![Ok(LlmChunk::text(
            "我们可以学一下，以学单词列表已经更新。",
        ))])
    });
    let mut setup = Setup::saying(vec![heard("我们可以学一下以学单词列表已经更新", "zh")]);
    setup.llm = Some(Arc::clone(&llm) as Arc<dyn LlmEngine>);
    let (mut pipeline, log) = setup.build();

    let mut req = request("zh", true);
    req.terms = vec![learned];
    req.correction = Some(correction_request("Fix punctuation only."));
    pipeline.start(req).unwrap();
    let outcome = pipeline.finish().unwrap();

    let expected = "我们可以学一下，已学单词列表已经更新。";
    assert!(outcome.corrected);
    assert_eq!(outcome.transcript.final_text.as_deref(), Some(expected));
    assert_eq!(log.lock().unwrap().inserted[0].0, expected);
}

#[test]
fn skipped_short_correction_does_not_emit_llm_processing_event() {
    let llm = RecordingLlm::replying(|_| Ok(vec![Ok(LlmChunk::text("Hi."))]));
    let mut setup = Setup::saying(vec![heard("hi", "en")]);
    setup.llm = Some(Arc::clone(&llm) as Arc<dyn LlmEngine>);
    let (mut pipeline, log) = setup.build();

    let mut req = request("en", true);
    req.correction = Some(correction_request("Fix typos only."));
    pipeline.start(req).unwrap();
    let outcome = pipeline.finish().unwrap();

    assert!(!outcome.corrected);
    assert!(llm.calls().is_empty());
    let events = &log.lock().unwrap().events;
    assert!(
        events
            .iter()
            .all(|event| !matches!(event, PipelineEvent::LlmProcessing { .. })),
        "skipped short correction must not emit LlmProcessing: {events:?}"
    );
}
