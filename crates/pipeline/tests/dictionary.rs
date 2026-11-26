mod support;

use std::collections::VecDeque;

use dictation_types::{ChineseScript, OutputTiming, Term, TermId, TermKind, TermSource};
use pipeline::PipelineEvent;
use support::live::{RecordingInjector, live_request};
use support::stepped::{CUT_SAMPLE, SILENCE_SAMPLE, SPEECH_SAMPLE, stepped_pipeline_with};
use support::streaming::{
    SessionScript, build_streaming_harness, final_transcript, partial_transcript,
};
use support::{Setup, heard, request, wait_until};

fn term(id: &str, canonical: &str, aliases: &[&str]) -> Term {
    Term::new(TermId::new(id), canonical, TermKind::ProperNoun, None)
        .unwrap()
        .with_aliases(aliases.iter().copied())
}

#[test]
fn cleaning_restores_aliases_in_chinese_english_and_mixed_text_without_hotwords() {
    let terms = vec![
        term("1", "张伟", &["章伟"]),
        term("2", "VoiceDeck", &["赛索", "say so"]),
        term("3", "PostgreSQL", &["postgres"]),
        term("4", "Node.js", &["node js"]),
    ];

    let (mut pipeline, log) = Setup::saying(vec![heard(
        "uh 今天和章伟用赛索和node js把postgres数据导出来，say so很好用。",
        "zh",
    )])
    .build();

    let mut req = request("zh+en", true);
    assert!(req.recognition.hotwords.is_empty());
    req.terms = terms;
    pipeline.start(req).unwrap();
    let outcome = pipeline.finish().unwrap();

    let expected = "今天和张伟用VoiceDeck和Node.js把PostgreSQL数据导出来，VoiceDeck很好用。";
    assert_eq!(outcome.transcript.final_text.as_deref(), Some(expected));
    assert_eq!(log.lock().unwrap().inserted[0].0, expected);
}

#[test]
fn canonical_spelling_wins_over_chinese_script_conversion_and_works_in_live_output() {
    let (mut pipeline, _) = Setup::saying(vec![heard("今天和章伟开会", "zh")]).build();
    let mut req = request("zh", false);
    req.chinese_script = Some(ChineseScript::TraditionalTaiwan);
    req.terms = vec![term("1", "张伟", &["章偉"])];
    pipeline.start(req).unwrap();
    let outcome = pipeline.finish().unwrap();
    assert_eq!(
        outcome.transcript.final_text.as_deref(),
        Some("今天和张伟開會")
    );

    let (injector, state) = RecordingInjector::new();
    let mut h = stepped_pipeline_with(
        vec![
            (heard("I use say so", "en"), None),
            (heard("with postgres.", "en"), None),
        ],
        injector,
        None,
        true,
    );
    let mut req = live_request("en", true);
    req.output = OutputTiming::Live;
    req.terms = vec![
        term("1", "VoiceDeck", &["say so"]),
        term("2", "PostgreSQL", &["postgres"]),
    ];
    h.pipeline.start(req).unwrap();
    h.audio.send(vec![CUT_SAMPLE; 16]).unwrap();
    wait_until(|| state.lock().unwrap().replace_calls.len() == 1);
    h.audio.send(vec![SPEECH_SAMPLE; 16]).unwrap();
    h.audio.send(vec![SILENCE_SAMPLE; 16]).unwrap();
    wait_until(|| state.lock().unwrap().replace_calls.len() == 2);
    let outcome = h.pipeline.finish().unwrap();

    assert_eq!(
        outcome.transcript.final_text.as_deref(),
        Some("I use VoiceDeck with PostgreSQL.")
    );
    assert_eq!(
        state.lock().unwrap().screen,
        "I use VoiceDeck with PostgreSQL."
    );
}

#[test]
fn streaming_sessions_restore_aliases_in_both_pending_partials_and_final_text() {
    let (injector, state) = RecordingInjector::new();
    let mut h = build_streaming_harness(
        vec![SessionScript {
            push_replies: VecDeque::from([
                Some(partial_transcript(&[], Some("用赛索"))),
                Some(partial_transcript(&["用赛索"], Some("连接postgres"))),
            ]),
            poll_replies: VecDeque::new(),
            final_reply: final_transcript(&["用赛索", "连接postgres"]),
        }],
        None,
        injector,
    );

    let mut req = request("zh+en", true);
    req.output = OutputTiming::Live;
    req.terms = vec![
        term("1", "VoiceDeck", &["赛索"]),
        term("2", "PostgreSQL", &["postgres"]),
    ];
    h.pipeline.start(req).unwrap();

    let partials = || -> Vec<(String, String)> {
        h.events
            .lock()
            .unwrap()
            .iter()
            .filter_map(|event| match event {
                PipelineEvent::Partial {
                    stable, pending, ..
                } => Some((stable.clone(), pending.clone())),
                _ => None,
            })
            .collect()
    };

    h.audio.send(vec![0.2; 320]).unwrap();
    wait_until(|| partials().len() == 1);
    assert_eq!(partials()[0], (String::new(), "用VoiceDeck".to_owned()));

    h.audio.send(vec![0.2; 320]).unwrap();
    wait_until(|| partials().len() == 2);
    assert_eq!(
        partials()[1],
        ("用VoiceDeck".to_owned(), "连接PostgreSQL".to_owned())
    );

    let outcome = h.pipeline.finish().unwrap();
    assert_eq!(
        outcome.transcript.final_text.as_deref(),
        Some("用VoiceDeck连接PostgreSQL")
    );
    assert_eq!(state.lock().unwrap().screen, "用VoiceDeck连接PostgreSQL");
}

#[test]
fn cleaning_does_not_corrupt_cross_word_substrings_for_unspaced_aliases() {
    for source in [TermSource::Learned, TermSource::Manual] {
        let terms = vec![
            Term::new(TermId::new("1"), "已学", TermKind::Word, None)
                .unwrap()
                .with_source(source)
                .with_aliases(["以学"]),
            Term::new(TermId::new("2"), "张伟", TermKind::ProperNoun, None)
                .unwrap()
                .with_source(source)
                .with_aliases(["章伟"]),
        ];

        let (mut pipeline, log) = Setup::saying(vec![heard(
            "可以学习，我们可以学一下，今天和章伟看以学单词列表。",
            "zh",
        )])
        .build();

        let mut req = request("zh", true);
        req.terms = terms;
        pipeline.start(req).unwrap();
        let outcome = pipeline.finish().unwrap();

        let expected = "可以学习，我们可以学一下，今天和张伟看已学单词列表。";
        assert_eq!(outcome.transcript.final_text.as_deref(), Some(expected));
        assert_eq!(log.lock().unwrap().inserted[0].0, expected);
    }
}
