mod support;

use std::sync::Arc;

use dictation_types::{ChineseScript, ErrorKind, OutputTiming, TranscriptId};
use pipeline::{DictationState, PipelineEvent};
use support::stepped::{CUT_SAMPLE, Gate, SILENCE_SAMPLE, SPEECH_SAMPLE, stepped_pipeline};
use support::{Setup, heard, request, wait_until};

fn partials(events: &[PipelineEvent]) -> Vec<(TranscriptId, String, String)> {
    events
        .iter()
        .filter_map(|event| match event {
            PipelineEvent::Partial {
                id,
                stable,
                pending,
            } => Some((id.clone(), stable.clone(), pending.clone())),
            _ => None,
        })
        .collect()
}

fn assert_stable_monotonic_and_prefix_of(
    partials: &[(TranscriptId, String, String)],
    final_text: &str,
) {
    for pair in partials.windows(2) {
        assert!(
            pair[1].1.starts_with(&pair[0].1),
            "stable shrank or changed prefix: {:?} -> {:?}",
            pair[0].1,
            pair[1].1
        );
    }
    if let Some((_, last_stable, _)) = partials.last() {
        assert!(
            final_text.starts_with(last_stable),
            "last stable {last_stable:?} is not a prefix of final text {final_text:?}"
        );
    }
}

#[test]
fn streaming_pieces_emit_monotonic_partials_for_every_output_timing() {
    for timing in OutputTiming::ALL {
        let mut setup = Setup::saying(vec![
            heard("Uh, we meet", "en"),
            heard("at noon", "en"),
            heard("tomorrow.", "en"),
        ]);
        setup.streaming = true;
        let (mut pipeline, log) = setup.build();

        let mut req = request("en", true);
        req.output = timing;
        let id = pipeline.start(req).unwrap();
        wait_until(|| partials(&log.lock().unwrap().events).len() == 3);
        assert_eq!(
            pipeline.state(),
            DictationState::Recording,
            "partials arrive while recording ({timing:?})"
        );

        let outcome = pipeline.finish().unwrap();
        let final_text = outcome.transcript.final_text.as_deref().unwrap();
        assert_eq!(final_text, "We meet at noon tomorrow.");

        let log = log.lock().unwrap();
        let emitted = partials(&log.events);
        assert_eq!(
            emitted,
            vec![
                (id.clone(), "We meet".to_owned(), String::new()),
                (id.clone(), "We meet at noon".to_owned(), String::new()),
                (
                    id.clone(),
                    "We meet at noon tomorrow.".to_owned(),
                    String::new(),
                ),
            ],
            "timing={timing:?}"
        );
        assert_stable_monotonic_and_prefix_of(&emitted, final_text);
        assert_eq!(emitted.last().unwrap().1, final_text);

        let recording_at = log
            .events
            .iter()
            .position(|e| {
                matches!(
                    e,
                    PipelineEvent::StateChanged {
                        to: DictationState::Recording,
                        ..
                    }
                )
            })
            .unwrap();
        let first_partial_at = log
            .events
            .iter()
            .position(|e| matches!(e, PipelineEvent::Partial { .. }))
            .unwrap();
        let last_partial_at = log
            .events
            .iter()
            .rposition(|e| matches!(e, PipelineEvent::Partial { .. }))
            .unwrap();
        let idle_at = log
            .events
            .iter()
            .position(|e| {
                matches!(
                    e,
                    PipelineEvent::StateChanged {
                        to: DictationState::Idle,
                        ..
                    }
                )
            })
            .unwrap();
        assert!(recording_at < first_partial_at, "timing={timing:?}");
        assert!(last_partial_at < idle_at, "timing={timing:?}");
        assert!(matches!(
            log.events.last(),
            Some(PipelineEvent::Completed { .. })
        ));
    }
}

#[test]
fn short_dictation_emits_partial_when_rest_is_recognised() {
    let (mut pipeline, log) =
        Setup::saying(vec![heard("Uh, we meet", "en"), heard("at noon", "en")]).build();
    let id = pipeline.start(request("en", true)).unwrap();
    let outcome = pipeline.finish().unwrap();
    let final_text = outcome.transcript.final_text.as_deref().unwrap();
    assert_eq!(final_text, "We meet at noon");

    let log = log.lock().unwrap();
    let emitted = partials(&log.events);
    assert_eq!(
        emitted,
        vec![(id, "We meet at noon".to_owned(), String::new())]
    );
    assert_stable_monotonic_and_prefix_of(&emitted, final_text);

    let processing_at = log
        .events
        .iter()
        .position(|e| {
            matches!(
                e,
                PipelineEvent::StateChanged {
                    to: DictationState::Processing,
                    ..
                }
            )
        })
        .unwrap();
    let partial_at = log
        .events
        .iter()
        .position(|e| matches!(e, PipelineEvent::Partial { .. }))
        .unwrap();
    let idle_at = log
        .events
        .iter()
        .position(|e| {
            matches!(
                e,
                PipelineEvent::StateChanged {
                    to: DictationState::Idle,
                    ..
                }
            )
        })
        .unwrap();
    assert!(processing_at < partial_at);
    assert!(partial_at < idle_at);
}

#[test]
fn unchanged_or_empty_cleaned_text_does_not_emit_duplicate_or_blank_partials() {
    for pieces in [
        vec![],
        vec![heard("uh", "en")],
        vec![heard("uh", "en"), heard("um", "en")],
    ] {
        let mut setup = Setup::saying(pieces);
        setup.streaming = true;
        let (mut pipeline, log) = setup.build();
        pipeline.start(request("en", true)).unwrap();
        pipeline.finish().unwrap();
        assert!(partials(&log.lock().unwrap().events).is_empty());
    }

    let mut setup = Setup::saying(vec![
        heard("Hello", "en"),
        heard("uh", "en"),
        heard("world", "en"),
    ]);
    setup.streaming = true;
    let (mut pipeline, log) = setup.build();
    let id = pipeline.start(request("en", true)).unwrap();
    wait_until(|| log.lock().unwrap().recognised == 3);
    let outcome = pipeline.finish().unwrap();

    let emitted = partials(&log.lock().unwrap().events);
    assert_eq!(
        emitted,
        vec![
            (id.clone(), "Hello".to_owned(), String::new()),
            (id, "Hello world".to_owned(), String::new()),
        ]
    );
    assert_stable_monotonic_and_prefix_of(
        &emitted,
        outcome.transcript.final_text.as_deref().unwrap(),
    );
}

#[test]
fn ahead_recognition_emits_pending_while_recording_and_promotes_on_finish() {
    let speech = vec![0.5; 16];
    let silence = vec![0.0; 16];
    let mut setup = Setup::saying(vec![heard("hello", "en")]);
    setup.heard = Some(vec![speech, silence]);
    let (mut pipeline, log) = setup.build();

    let mut req = request("en", true);
    req.output = OutputTiming::Live;
    let id = pipeline.start(req).unwrap();
    wait_until(|| partials(&log.lock().unwrap().events).len() == 1);
    assert_eq!(pipeline.state(), DictationState::Recording);
    assert_eq!(
        partials(&log.lock().unwrap().events),
        vec![(id.clone(), String::new(), "hello".to_owned())]
    );

    let outcome = pipeline.finish().unwrap();
    let final_text = outcome.transcript.final_text.as_deref().unwrap();
    assert_eq!(final_text, "hello");

    let emitted = partials(&log.lock().unwrap().events);
    assert_eq!(
        emitted,
        vec![
            (id.clone(), String::new(), "hello".to_owned()),
            (id, "hello".to_owned(), String::new()),
        ]
    );
    assert_stable_monotonic_and_prefix_of(&emitted, final_text);
}

#[test]
fn ahead_rewrites_deduplicates_and_cuts_without_flashing_empty_pending() {
    let mut h = stepped_pipeline(vec![
        (heard("First.", "en"), None),
        (heard("Second draft", "en"), None),
        (heard("Second revised", "en"), None),
        (heard("Second revised", "en"), None),
        (heard("Second final.", "en"), None),
    ]);

    let mut req = request("en", true);
    req.output = OutputTiming::Live;
    let id = h.pipeline.start(req).unwrap();

    h.audio.send(vec![CUT_SAMPLE; 16]).unwrap();
    wait_until(|| partials(&h.events.lock().unwrap()).len() == 1);
    std::thread::sleep(std::time::Duration::from_millis(10));

    h.audio.send(vec![SPEECH_SAMPLE; 16]).unwrap();
    h.audio.send(vec![SILENCE_SAMPLE; 16]).unwrap();
    wait_until(|| partials(&h.events.lock().unwrap()).len() == 2);
    std::thread::sleep(std::time::Duration::from_millis(10));

    h.audio.send(vec![SPEECH_SAMPLE; 16]).unwrap();
    h.audio.send(vec![SILENCE_SAMPLE; 16]).unwrap();
    wait_until(|| partials(&h.events.lock().unwrap()).len() == 3);
    std::thread::sleep(std::time::Duration::from_millis(10));

    h.audio.send(vec![SILENCE_SAMPLE; 16]).unwrap();
    wait_until(|| *h.calls.lock().unwrap() == 4);
    assert_eq!(partials(&h.events.lock().unwrap()).len(), 3);

    std::thread::sleep(std::time::Duration::from_millis(10));
    h.audio.send(vec![CUT_SAMPLE; 16]).unwrap();
    wait_until(|| partials(&h.events.lock().unwrap()).len() == 4);

    let outcome = h.pipeline.finish().unwrap();
    let final_text = outcome.transcript.final_text.as_deref().unwrap();
    assert_eq!(final_text, "First. Second final.");

    let emitted = partials(&h.events.lock().unwrap());
    assert_eq!(
        emitted,
        vec![
            (id.clone(), "First.".to_owned(), String::new()),
            (id.clone(), "First.".to_owned(), " Second draft".to_owned()),
            (
                id.clone(),
                "First.".to_owned(),
                " Second revised".to_owned(),
            ),
            (id, "First. Second final.".to_owned(), String::new()),
        ]
    );
    assert_stable_monotonic_and_prefix_of(&emitted, final_text);
}

#[test]
fn partial_matches_cleaning_and_joining_across_scripts_and_punctuation() {
    let mut h = stepped_pipeline(vec![
        (heard("软件", "zh"), None),
        (heard("开发", "zh"), None),
    ]);
    let mut req = request("zh", true);
    req.output = OutputTiming::Live;
    req.chinese_script = Some(ChineseScript::TraditionalTaiwan);
    let id = h.pipeline.start(req).unwrap();

    h.audio.send(vec![CUT_SAMPLE; 16]).unwrap();
    wait_until(|| partials(&h.events.lock().unwrap()).len() == 1);
    std::thread::sleep(std::time::Duration::from_millis(10));

    h.audio.send(vec![SPEECH_SAMPLE; 16]).unwrap();
    h.audio.send(vec![SILENCE_SAMPLE; 16]).unwrap();
    wait_until(|| partials(&h.events.lock().unwrap()).len() == 2);

    let outcome = h.pipeline.finish().unwrap();
    let final_text = outcome.transcript.final_text.as_deref().unwrap();
    let emitted = partials(&h.events.lock().unwrap());
    assert_eq!(
        emitted,
        vec![
            (id.clone(), "軟件".to_owned(), String::new()),
            (id.clone(), "軟件".to_owned(), "開發".to_owned()),
            (id, "軟件開發".to_owned(), String::new()),
        ]
    );
    assert_eq!(final_text, "軟件開發");
    assert_stable_monotonic_and_prefix_of(&emitted, final_text);

    let mut h = stepped_pipeline(vec![
        (heard("We meet", "en"), None),
        (heard(", right?", "en"), None),
    ]);
    let mut req = request("en", true);
    req.output = OutputTiming::Live;
    let id = h.pipeline.start(req).unwrap();

    h.audio.send(vec![CUT_SAMPLE; 16]).unwrap();
    wait_until(|| partials(&h.events.lock().unwrap()).len() == 1);
    std::thread::sleep(std::time::Duration::from_millis(10));

    h.audio.send(vec![SPEECH_SAMPLE; 16]).unwrap();
    h.audio.send(vec![SILENCE_SAMPLE; 16]).unwrap();
    wait_until(|| partials(&h.events.lock().unwrap()).len() == 2);

    let outcome = h.pipeline.finish().unwrap();
    let final_text = outcome.transcript.final_text.as_deref().unwrap();
    let emitted = partials(&h.events.lock().unwrap());
    assert_eq!(
        emitted,
        vec![
            (id.clone(), "We meet".to_owned(), String::new()),
            (id.clone(), "We meet".to_owned(), ", right?".to_owned()),
            (id, "We meet, right?".to_owned(), String::new()),
        ]
    );
    assert_eq!(final_text, "We meet, right?");
    assert_stable_monotonic_and_prefix_of(&emitted, final_text);
}

#[test]
fn cancelling_recording_or_in_flight_recognition_emits_no_further_partials() {
    let gate = Arc::new(Gate::new());
    let mut h = stepped_pipeline(vec![
        (heard("First part", "en"), None),
        (heard("Should not appear", "en"), Some(Arc::clone(&gate))),
    ]);

    let id = h.pipeline.start(request("en", true)).unwrap();
    h.audio.send(vec![CUT_SAMPLE; 16]).unwrap();
    wait_until(|| partials(&h.events.lock().unwrap()).len() == 1);

    h.audio.send(vec![CUT_SAMPLE; 16]).unwrap();
    gate.wait_entered();

    h.pipeline.cancel_recording().unwrap();
    assert_eq!(*h.calls.lock().unwrap(), 2);

    let recorded = h.events.lock().unwrap();
    let emitted = partials(&recorded);
    assert_eq!(emitted, vec![(id, "First part".to_owned(), String::new())]);
    let cancelled_at = recorded
        .iter()
        .position(|e| matches!(e, PipelineEvent::Cancelled { .. }))
        .unwrap();
    assert!(
        recorded[cancelled_at + 1..]
            .iter()
            .all(|e| !matches!(e, PipelineEvent::Partial { .. })),
        "no partial may follow Cancelled"
    );

    let ahead_gate = Arc::new(Gate::new());
    let mut h = stepped_pipeline(vec![(
        heard("Pending should not appear", "en"),
        Some(Arc::clone(&ahead_gate)),
    )]);
    let mut req = request("en", true);
    req.output = OutputTiming::Live;
    h.pipeline.start(req).unwrap();
    h.audio.send(vec![SPEECH_SAMPLE; 16]).unwrap();
    h.audio.send(vec![SILENCE_SAMPLE; 16]).unwrap();
    ahead_gate.wait_entered();
    h.pipeline.cancel_recording().unwrap();
    assert_eq!(*h.calls.lock().unwrap(), 1);
    assert!(partials(&h.events.lock().unwrap()).is_empty());

    let (mut pipeline, log) = Setup::saying(vec![heard("fresh", "en")]).build();
    let cancel = pipeline.cancel_handle();
    pipeline.start(request("en", true)).unwrap();
    cancel.cancel();
    assert_eq!(pipeline.finish().unwrap_err().kind, ErrorKind::Cancelled);
    assert!(partials(&log.lock().unwrap().events).is_empty());

    let next_id = pipeline.start(request("en", true)).unwrap();
    let outcome = pipeline.finish().unwrap();
    assert_eq!(outcome.transcript.final_text.as_deref(), Some("fresh"));
    let emitted = partials(&log.lock().unwrap().events);
    assert_eq!(emitted, vec![(next_id, "fresh".to_owned(), String::new())]);
}
