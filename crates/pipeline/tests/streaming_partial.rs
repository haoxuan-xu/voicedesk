mod support;

use std::collections::VecDeque;
use std::sync::atomic::Ordering;

use dictation_types::{ChineseScript, ErrorKind, OutputTiming};
use pipeline::{DictationState, PartialTuning, PipelineEvent};
use support::live::{RecordingInjector, live_request};
use support::streaming::{
    SessionScript, build_streaming_harness, final_transcript, partial_transcript,
};
use support::{request, wait_until};

fn partials(events: &[PipelineEvent]) -> Vec<(String, String)> {
    events
        .iter()
        .filter_map(|e| match e {
            PipelineEvent::Partial {
                stable, pending, ..
            } => Some((stable.clone(), pending.clone())),
            _ => None,
        })
        .collect()
}

#[test]
fn streaming_partials_drive_page_events_while_speaking_and_live_cursor() {
    for timing in OutputTiming::ALL {
        let (injector, inj_state) = RecordingInjector::new();
        let mut h = build_streaming_harness(
            vec![SessionScript {
                push_replies: VecDeque::from([
                    Some(partial_transcript(&[], Some("Uh, hel"))),
                    Some(partial_transcript(&[], Some("Uh, hello"))),
                    Some(partial_transcript(&["Uh, hello."], Some("wor"))),
                ]),
                poll_replies: VecDeque::new(),
                final_reply: final_transcript(&["Uh, hello.", "World."]),
            }],
            None,
            injector,
        );

        let mut req = request("en", true);
        req.output = timing;
        h.pipeline.start(req).unwrap();

        h.audio.send(vec![0.2; 320]).unwrap();
        wait_until(|| partials(&h.events.lock().unwrap()).len() == 1);
        assert_eq!(h.pipeline.state(), DictationState::Recording);

        h.audio.send(vec![0.2; 320]).unwrap();
        wait_until(|| partials(&h.events.lock().unwrap()).len() == 2);

        h.audio.send(vec![0.2; 320]).unwrap();
        wait_until(|| partials(&h.events.lock().unwrap()).len() == 3);

        if timing == OutputTiming::WhileSpeaking {
            wait_until(|| inj_state.lock().unwrap().screen == "Hello.");
            assert_eq!(inj_state.lock().unwrap().screen, "Hello.");
        } else if timing == OutputTiming::Live {
            wait_until(|| inj_state.lock().unwrap().screen == "Hello. wor");
            assert_eq!(inj_state.lock().unwrap().screen, "Hello. wor");
        } else {
            assert_eq!(inj_state.lock().unwrap().screen, "");
        }

        let outcome = h.pipeline.finish().unwrap();
        assert_eq!(
            outcome.transcript.final_text.as_deref(),
            Some("Hello. World.")
        );
        assert!(h.state.saw_streaming_opt.load(Ordering::SeqCst));

        assert_eq!(
            partials(&h.events.lock().unwrap()),
            vec![
                (String::new(), "Hel".to_owned()),
                (String::new(), "Hello".to_owned()),
                ("Hello.".to_owned(), " wor".to_owned()),
                ("Hello. World.".to_owned(), String::new()),
            ],
            "timing={timing:?}"
        );

        let inj = inj_state.lock().unwrap();
        assert_eq!(inj.screen, "Hello. World.", "timing={timing:?}");
        if timing == OutputTiming::Live {
            assert_eq!(
                inj.replace_calls,
                vec![
                    (String::new(), "Hel".to_owned()),
                    ("Hel".to_owned(), "Hello".to_owned()),
                    ("Hello".to_owned(), "Hello. wor".to_owned()),
                    (" wor".to_owned(), " World.".to_owned()),
                ]
            );
            assert!(inj.insert_calls.is_empty());
        } else if timing == OutputTiming::WhileSpeaking {
            assert!(inj.replace_calls.is_empty());
            let texts: Vec<&str> = inj.insert_calls.iter().map(|(t, _)| t.as_str()).collect();
            assert_eq!(texts, ["Hello.", " World."]);
        } else {
            assert!(inj.replace_calls.is_empty());
            let texts: Vec<&str> = inj.insert_calls.iter().map(|(t, _)| t.as_str()).collect();
            assert_eq!(texts, ["Hello. World."]);
        }
    }
}

#[test]
fn streaming_poll_delivers_async_partials_and_throttling_flushes_trailing_update() {
    let (injector, _) = RecordingInjector::new();
    let mut h = build_streaming_harness(
        vec![SessionScript {
            push_replies: VecDeque::from([
                Some(partial_transcript(&[], Some("one"))),
                Some(partial_transcript(&[], Some("one two"))),
                Some(partial_transcript(&[], Some("one two three"))),
            ]),
            poll_replies: VecDeque::from([
                None,
                Some(partial_transcript(&[], Some("one two three four"))),
            ]),
            final_reply: final_transcript(&["one two three four"]),
        }],
        None,
        injector,
    );

    let mut req = request("en", false);
    req.partial = PartialTuning {
        min_interval_ms: 80,
        poll_interval_ms: 15,
        ahead_interval_ms: 0,
    };
    h.pipeline.start(req).unwrap();

    h.audio.send(vec![0.1; 160]).unwrap();
    h.audio.send(vec![0.1; 160]).unwrap();
    h.audio.send(vec![0.1; 160]).unwrap();

    wait_until(|| {
        partials(&h.events.lock().unwrap())
            .iter()
            .any(|(_, p)| p == "one two three four")
    });

    let outcome = h.pipeline.finish().unwrap();
    assert_eq!(
        outcome.transcript.final_text.as_deref(),
        Some("one two three four")
    );

    let emitted = partials(&h.events.lock().unwrap());
    assert_eq!(emitted.first(), Some(&(String::new(), "one".to_owned())));
    assert_eq!(
        emitted.last(),
        Some(&("one two three four".to_owned(), String::new()))
    );
    assert!(
        !emitted.iter().any(|(_, p)| p == "one two"),
        "expected throttling to coalesce rapid intermediate partial: {emitted:?}"
    );
}

#[test]
fn streaming_cleans_chinese_punctuation_spacing_and_script_consistently() {
    let (injector, inj_state) = RecordingInjector::new();
    let mut h = build_streaming_harness(
        vec![SessionScript {
            push_replies: VecDeque::from([
                Some(partial_transcript(&[], Some("软件开发 ，"))),
                Some(partial_transcript(&["软件开发 ，"], Some("正在进行"))),
            ]),
            poll_replies: VecDeque::new(),
            final_reply: final_transcript(&["软件开发 ，", "正在进行。"]),
        }],
        None,
        injector,
    );

    let mut req = live_request("zh", true);
    req.chinese_script = Some(ChineseScript::TraditionalTaiwan);
    h.pipeline.start(req).unwrap();

    h.audio.send(vec![0.2; 320]).unwrap();
    wait_until(|| partials(&h.events.lock().unwrap()).len() == 1);
    h.audio.send(vec![0.2; 320]).unwrap();
    wait_until(|| partials(&h.events.lock().unwrap()).len() == 2);

    let outcome = h.pipeline.finish().unwrap();
    assert_eq!(
        outcome.transcript.final_text.as_deref(),
        Some("軟件開發，正在進行。")
    );
    assert_eq!(
        partials(&h.events.lock().unwrap()),
        vec![
            (String::new(), "軟件開發，".to_owned()),
            ("軟件開發，".to_owned(), "正在進行".to_owned()),
            ("軟件開發，正在進行。".to_owned(), String::new()),
        ]
    );
    assert_eq!(inj_state.lock().unwrap().screen, "軟件開發，正在進行。");
}

#[test]
fn streaming_rotates_sessions_at_max_duration_and_cancels_cleanly_in_live_mode() {
    let (injector, inj_state) = RecordingInjector::new();
    let mut h = build_streaming_harness(
        vec![
            SessionScript {
                push_replies: VecDeque::from([Some(partial_transcript(&[], Some("Part one")))]),
                poll_replies: VecDeque::new(),
                final_reply: final_transcript(&["Part one."]),
            },
            SessionScript {
                push_replies: VecDeque::from([Some(partial_transcript(&[], Some("Part two")))]),
                poll_replies: VecDeque::new(),
                final_reply: final_transcript(&["Part two."]),
            },
        ],
        Some(1),
        injector,
    );
    h.pipeline.start(live_request("en", false)).unwrap();

    h.audio.send(vec![0.2; 10_000]).unwrap();
    wait_until(|| partials(&h.events.lock().unwrap()).len() == 1);
    h.audio.send(vec![0.2; 14_000]).unwrap();
    wait_until(|| h.state.sessions_started.load(Ordering::SeqCst) == 2);

    let outcome = h.pipeline.finish().unwrap();
    assert_eq!(
        outcome.transcript.final_text.as_deref(),
        Some("Part one. Part two.")
    );
    assert_eq!(
        *h.state.pushed_per_session.lock().unwrap(),
        vec![16_000, 8_000]
    );
    assert_eq!(inj_state.lock().unwrap().screen, "Part one. Part two.");

    let (injector, inj_state) = RecordingInjector::new();
    let mut h = build_streaming_harness(
        vec![SessionScript {
            push_replies: VecDeque::from([Some(partial_transcript(
                &["Keep."],
                Some("discard me"),
            ))]),
            poll_replies: VecDeque::new(),
            final_reply: final_transcript(&["Keep.", "never"]),
        }],
        None,
        injector,
    );

    let mut invalid = live_request("en", false);
    invalid.partial.poll_interval_ms = 0;
    assert_eq!(
        h.pipeline.start(invalid).unwrap_err().kind,
        ErrorKind::Validation
    );

    h.pipeline.start(live_request("en", false)).unwrap();
    h.audio.send(vec![0.2; 320]).unwrap();
    wait_until(|| inj_state.lock().unwrap().screen == "Keep. discard me");

    h.pipeline.cancel_recording().unwrap();
    assert_eq!(h.state.sessions_cancelled.load(Ordering::SeqCst), 1);
    assert_eq!(inj_state.lock().unwrap().screen, "Keep.");
    let events = h.events.lock().unwrap();
    assert!(matches!(
        events.last(),
        Some(PipelineEvent::Cancelled { .. })
    ));
}

#[test]
fn streaming_finish_preserves_tail_and_pending_when_final_rewrites_committed_prefix() {
    for timing in OutputTiming::ALL {
        let (injector, inj_state) = RecordingInjector::new();
        let mut h = build_streaming_harness(
            vec![SessionScript {
                push_replies: VecDeque::from([Some(partial_transcript(&["Hello."], Some("wor")))]),
                poll_replies: VecDeque::new(),
                final_reply: final_transcript(&["Hello,", "World!"]),
            }],
            None,
            injector,
        );

        let mut req = request("en", false);
        req.output = timing;
        h.pipeline.start(req).unwrap();

        h.audio.send(vec![0.2; 320]).unwrap();
        wait_until(|| partials(&h.events.lock().unwrap()).len() == 1);

        let outcome = h.pipeline.finish().unwrap();
        assert_eq!(
            outcome.transcript.final_text.as_deref(),
            Some("Hello. World!"),
            "timing={timing:?}"
        );
        assert_eq!(
            partials(&h.events.lock().unwrap()).last(),
            Some(&("Hello. World!".to_owned(), String::new())),
            "timing={timing:?}"
        );

        let inj = inj_state.lock().unwrap();
        assert_eq!(inj.screen, "Hello. World!", "timing={timing:?}");
        if timing == OutputTiming::Live {
            assert_eq!(
                inj.replace_calls,
                vec![
                    (String::new(), "Hello. wor".to_owned()),
                    (" wor".to_owned(), " World!".to_owned()),
                ]
            );
            assert!(inj.insert_calls.is_empty());
        } else if timing == OutputTiming::WhileSpeaking {
            let texts: Vec<&str> = inj.insert_calls.iter().map(|(t, _)| t.as_str()).collect();
            assert_eq!(texts, ["Hello.", " World!"]);
        } else {
            let texts: Vec<&str> = inj.insert_calls.iter().map(|(t, _)| t.as_str()).collect();
            assert_eq!(texts, ["Hello. World!"]);
        }
    }

    for (lang, stable, pending, final_text, expected) in [
        (
            "en",
            "We met.",
            "at",
            "We meet at noon.",
            "We met. at noon.",
        ),
        (
            "zh",
            "今天很好。",
            "明天",
            "今天很好，明天更好。",
            "今天很好。明天更好。",
        ),
    ] {
        let (injector, inj_state) = RecordingInjector::new();
        let mut h = build_streaming_harness(
            vec![SessionScript {
                push_replies: VecDeque::from([Some(partial_transcript(&[stable], Some(pending)))]),
                poll_replies: VecDeque::new(),
                final_reply: final_transcript(&[final_text]),
            }],
            None,
            injector,
        );

        h.pipeline.start(live_request(lang, false)).unwrap();
        h.audio.send(vec![0.2; 320]).unwrap();
        wait_until(|| partials(&h.events.lock().unwrap()).len() == 1);

        let outcome = h.pipeline.finish().unwrap();
        assert_eq!(
            outcome.transcript.final_text.as_deref(),
            Some(expected),
            "lang={lang}"
        );
        assert_eq!(inj_state.lock().unwrap().screen, expected, "lang={lang}");
    }

    for final_segments in [vec!["Hello,"], vec![]] {
        let (injector, inj_state) = RecordingInjector::new();
        let mut h = build_streaming_harness(
            vec![SessionScript {
                push_replies: VecDeque::from([Some(partial_transcript(
                    &["Hello."],
                    Some("world"),
                ))]),
                poll_replies: VecDeque::new(),
                final_reply: final_transcript(&final_segments),
            }],
            None,
            injector,
        );

        h.pipeline.start(live_request("en", false)).unwrap();
        h.audio.send(vec![0.2; 320]).unwrap();
        wait_until(|| inj_state.lock().unwrap().screen == "Hello. world");

        let outcome = h.pipeline.finish().unwrap();
        assert_eq!(
            outcome.transcript.final_text.as_deref(),
            Some("Hello. world"),
            "final_segments={final_segments:?}"
        );
        assert_eq!(
            inj_state.lock().unwrap().screen,
            "Hello. world",
            "final_segments={final_segments:?}"
        );
    }

    let (injector, inj_state) = RecordingInjector::new();
    let mut h = build_streaming_harness(
        vec![SessionScript {
            push_replies: VecDeque::from([Some(partial_transcript(&["Hello world."], None))]),
            poll_replies: VecDeque::new(),
            final_reply: final_transcript(&["Hello,", "world!"]),
        }],
        None,
        injector,
    );
    h.pipeline.start(live_request("en", false)).unwrap();
    h.audio.send(vec![0.2; 320]).unwrap();
    wait_until(|| inj_state.lock().unwrap().screen == "Hello world.");
    let outcome = h.pipeline.finish().unwrap();
    assert_eq!(
        outcome.transcript.final_text.as_deref(),
        Some("Hello world.")
    );
    assert_eq!(inj_state.lock().unwrap().screen, "Hello world.");

    let (injector, inj_state) = RecordingInjector::new();
    let mut h = build_streaming_harness(
        vec![
            SessionScript {
                push_replies: VecDeque::from([Some(partial_transcript(&[], Some("Part one")))]),
                poll_replies: VecDeque::new(),
                final_reply: final_transcript(&["Part one."]),
            },
            SessionScript {
                push_replies: VecDeque::from([Some(partial_transcript(
                    &["Part two."],
                    Some("thr"),
                ))]),
                poll_replies: VecDeque::new(),
                final_reply: final_transcript(&["Part too,", "three!"]),
            },
        ],
        Some(1),
        injector,
    );
    h.pipeline.start(live_request("en", false)).unwrap();
    h.audio.send(vec![0.2; 10_000]).unwrap();
    wait_until(|| partials(&h.events.lock().unwrap()).len() == 1);
    h.audio.send(vec![0.2; 14_000]).unwrap();
    wait_until(|| partials(&h.events.lock().unwrap()).len() >= 3);
    let outcome = h.pipeline.finish().unwrap();
    assert_eq!(
        outcome.transcript.final_text.as_deref(),
        Some("Part one. Part two. three!")
    );
    assert_eq!(
        inj_state.lock().unwrap().screen,
        "Part one. Part two. three!"
    );

    let (injector, inj_state) = RecordingInjector::new();
    let mut h = build_streaming_harness(
        vec![SessionScript {
            push_replies: VecDeque::from([
                Some(partial_transcript(&["Hello."], Some("wor"))),
                Some(partial_transcript(&["Hello,", "world"], Some("today"))),
            ]),
            poll_replies: VecDeque::new(),
            final_reply: final_transcript(&["Hello,", "world", "today."]),
        }],
        None,
        injector,
    );
    h.pipeline.start(live_request("en", false)).unwrap();
    h.audio.send(vec![0.2; 320]).unwrap();
    wait_until(|| inj_state.lock().unwrap().screen == "Hello. wor");
    h.audio.send(vec![0.2; 320]).unwrap();
    wait_until(|| inj_state.lock().unwrap().screen == "Hello. world today");
    let outcome = h.pipeline.finish().unwrap();
    assert_eq!(
        outcome.transcript.final_text.as_deref(),
        Some("Hello. world today.")
    );
    assert_eq!(inj_state.lock().unwrap().screen, "Hello. world today.");
}
