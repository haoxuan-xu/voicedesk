mod support;

use std::collections::VecDeque;
use std::sync::Arc;

use dictation_api::LlmEngine;
use dictation_types::{AppError, ErrorKind, LlmChunk, PermissionKind};
use pipeline::{CorrectionRequest, DictationState, PipelineConfig, PipelineEvent};
use support::live::{RecordingInjector, live_request};
use support::llm::RecordingLlm;
use support::stepped::{CUT_SAMPLE, Gate, SILENCE_SAMPLE, SPEECH_SAMPLE, stepped_pipeline_with};
use support::{heard, wait_until};

#[test]
fn live_cancel_deletes_pending_text_and_keeps_committed_text() {
    let (injector, state) = RecordingInjector::new();
    let mut h = stepped_pipeline_with(
        vec![
            (heard("Committed.", "en"), None),
            (heard("temporary", "en"), None),
        ],
        injector,
        None,
        true,
    );
    h.pipeline.start(live_request("en", true)).unwrap();

    h.audio.send(vec![CUT_SAMPLE; 16]).unwrap();
    wait_until(|| state.lock().unwrap().replace_calls.len() == 1);

    h.audio.send(vec![SPEECH_SAMPLE; 16]).unwrap();
    h.audio.send(vec![SILENCE_SAMPLE; 16]).unwrap();
    wait_until(|| state.lock().unwrap().replace_calls.len() == 2);
    assert_eq!(state.lock().unwrap().screen, "Committed. temporary");

    h.pipeline.cancel_recording().unwrap();
    assert_eq!(h.pipeline.state(), DictationState::Idle);
    assert!(matches!(
        h.events.lock().unwrap().last(),
        Some(PipelineEvent::Cancelled { .. })
    ));

    let state = state.lock().unwrap();
    assert_eq!(state.screen, "Committed.");
    assert_eq!(
        state.replace_calls,
        vec![
            (String::new(), "Committed.".to_owned()),
            (String::new(), " temporary".to_owned()),
            (" temporary".to_owned(), String::new()),
        ]
    );

    let gate = Arc::new(Gate::new());
    let (injector, state) = RecordingInjector::new();
    let mut h = stepped_pipeline_with(
        vec![
            (heard("Keep", "en"), None),
            (heard("old draft", "en"), None),
            (heard("must not appear", "en"), Some(Arc::clone(&gate))),
        ],
        injector,
        None,
        true,
    );
    h.pipeline.start(live_request("en", true)).unwrap();

    h.audio.send(vec![CUT_SAMPLE; 16]).unwrap();
    wait_until(|| state.lock().unwrap().replace_calls.len() == 1);

    h.audio.send(vec![SPEECH_SAMPLE; 16]).unwrap();
    h.audio.send(vec![SILENCE_SAMPLE; 16]).unwrap();
    wait_until(|| state.lock().unwrap().replace_calls.len() == 2);

    h.audio.send(vec![SPEECH_SAMPLE; 16]).unwrap();
    h.audio.send(vec![SILENCE_SAMPLE; 16]).unwrap();
    gate.wait_entered();

    h.pipeline.cancel_recording().unwrap();
    let state = state.lock().unwrap();
    assert_eq!(state.screen, "Keep");
    assert_eq!(
        state.replace_calls,
        vec![
            (String::new(), "Keep".to_owned()),
            (String::new(), " old draft".to_owned()),
            (" old draft".to_owned(), String::new()),
        ]
    );

    let (injector, state) = RecordingInjector::new();
    let mut h = stepped_pipeline_with(
        vec![(heard("Stay", "en"), None), (heard("drop me", "en"), None)],
        injector,
        None,
        true,
    );
    let cancel = h.pipeline.cancel_handle();
    h.pipeline.start(live_request("en", true)).unwrap();

    h.audio.send(vec![CUT_SAMPLE; 16]).unwrap();
    wait_until(|| state.lock().unwrap().replace_calls.len() == 1);

    h.audio.send(vec![SPEECH_SAMPLE; 16]).unwrap();
    h.audio.send(vec![SILENCE_SAMPLE; 16]).unwrap();
    wait_until(|| state.lock().unwrap().replace_calls.len() == 2);

    cancel.cancel();
    let err = h.pipeline.finish().unwrap_err();
    assert_eq!(err.kind, ErrorKind::Cancelled);
    let state = state.lock().unwrap();
    assert_eq!(state.screen, "Stay");
    assert_eq!(
        state.replace_calls,
        vec![
            (String::new(), "Stay".to_owned()),
            (String::new(), " drop me".to_owned()),
            (" drop me".to_owned(), String::new()),
        ]
    );

    let (injector, state) = RecordingInjector::new();
    let mut h = stepped_pipeline_with(
        vec![(heard("Only committed", "en"), None)],
        injector,
        None,
        true,
    );
    h.pipeline.start(live_request("en", true)).unwrap();
    h.audio.send(vec![CUT_SAMPLE; 16]).unwrap();
    wait_until(|| state.lock().unwrap().replace_calls.len() == 1);
    h.pipeline.cancel_recording().unwrap();
    let state = state.lock().unwrap();
    assert_eq!(state.screen, "Only committed");
    assert_eq!(state.replace_calls.len(), 1);
}

#[test]
fn live_falls_back_to_while_speaking_when_replace_pending_fails() {
    for error in [
        AppError::unsupported("replace_pending not supported"),
        AppError::permission_denied(Some(PermissionKind::Accessibility), "accessibility missing"),
    ] {
        let (injector, state) = RecordingInjector::new();
        state.lock().unwrap().always_fail_replace = Some(error);
        let mut h = stepped_pipeline_with(
            vec![
                (heard("draft", "en"), None),
                (heard("We meet", "en"), None),
                (heard("ignored ahead", "en"), None),
                (heard("at noon.", "en"), None),
            ],
            injector,
            None,
            true,
        );
        h.pipeline.start(live_request("en", true)).unwrap();

        h.audio.send(vec![SPEECH_SAMPLE; 16]).unwrap();
        h.audio.send(vec![SILENCE_SAMPLE; 16]).unwrap();
        wait_until(|| state.lock().unwrap().replace_calls.len() == 1);

        h.audio.send(vec![CUT_SAMPLE; 16]).unwrap();
        wait_until(|| state.lock().unwrap().insert_calls.len() == 1);
        assert_eq!(h.pipeline.state(), DictationState::Recording);

        h.audio.send(vec![SPEECH_SAMPLE; 16]).unwrap();
        h.audio.send(vec![SILENCE_SAMPLE; 16]).unwrap();
        wait_until(|| *h.calls.lock().unwrap() == 3);
        assert_eq!(state.lock().unwrap().replace_calls.len(), 1);
        assert_eq!(state.lock().unwrap().insert_calls.len(), 1);

        h.audio.send(vec![CUT_SAMPLE; 16]).unwrap();
        wait_until(|| state.lock().unwrap().insert_calls.len() == 2);

        let outcome = h.pipeline.finish().unwrap();
        assert_eq!(
            outcome.transcript.final_text.as_deref(),
            Some("We meet at noon.")
        );
        let state = state.lock().unwrap();
        assert_eq!(state.replace_calls.len(), 1);
        let inserted_texts: Vec<&str> = state
            .insert_calls
            .iter()
            .map(|(text, _)| text.as_str())
            .collect();
        assert_eq!(inserted_texts, ["We meet", " at noon."]);
        assert_eq!(state.screen, "We meet at noon.");
    }

    let (injector, state) = RecordingInjector::new();
    state.lock().unwrap().replace_outcomes =
        VecDeque::from([None, Some(AppError::injection("key event failed"))]);
    let mut h = stepped_pipeline_with(
        vec![
            (heard("First.", "en"), None),
            (heard("Second.", "en"), None),
            (heard("Third.", "en"), None),
        ],
        injector,
        None,
        true,
    );
    h.pipeline.start(live_request("en", true)).unwrap();

    h.audio.send(vec![CUT_SAMPLE; 16]).unwrap();
    wait_until(|| state.lock().unwrap().replace_calls.len() == 1);
    assert_eq!(state.lock().unwrap().screen, "First.");

    h.audio.send(vec![CUT_SAMPLE; 16]).unwrap();
    wait_until(|| state.lock().unwrap().insert_calls.len() == 1);
    assert_eq!(state.lock().unwrap().screen, "First. Second.");

    h.audio.send(vec![CUT_SAMPLE; 16]).unwrap();
    wait_until(|| state.lock().unwrap().insert_calls.len() == 2);

    let outcome = h.pipeline.finish().unwrap();
    assert_eq!(
        outcome.transcript.final_text.as_deref(),
        Some("First. Second. Third.")
    );
    let state = state.lock().unwrap();
    assert_eq!(state.replace_calls.len(), 2);
    let inserted_texts: Vec<&str> = state
        .insert_calls
        .iter()
        .map(|(text, _)| text.as_str())
        .collect();
    assert_eq!(inserted_texts, [" Second.", " Third."]);
    assert_eq!(state.screen, "First. Second. Third.");

    let (injector, state) = RecordingInjector::new();
    state.lock().unwrap().replace_outcomes =
        VecDeque::from([None, None, Some(AppError::injection("key event lost"))]);
    let mut h = stepped_pipeline_with(
        vec![
            (heard("First.", "en"), None),
            (heard("draft one", "en"), None),
            (heard("draft two", "en"), None),
            (heard("final tail.", "en"), None),
        ],
        injector,
        None,
        true,
    );
    h.pipeline.start(live_request("en", true)).unwrap();

    h.audio.send(vec![CUT_SAMPLE; 16]).unwrap();
    wait_until(|| state.lock().unwrap().replace_calls.len() == 1);

    h.audio.send(vec![SPEECH_SAMPLE; 16]).unwrap();
    h.audio.send(vec![SILENCE_SAMPLE; 16]).unwrap();
    wait_until(|| state.lock().unwrap().replace_calls.len() == 2);

    h.audio.send(vec![SPEECH_SAMPLE; 16]).unwrap();
    h.audio.send(vec![SILENCE_SAMPLE; 16]).unwrap();
    wait_until(|| state.lock().unwrap().replace_calls.len() == 3);
    assert!(state.lock().unwrap().insert_calls.is_empty());

    h.audio.send(vec![SPEECH_SAMPLE; 16]).unwrap();
    let outcome = h.pipeline.finish().unwrap();
    assert_eq!(
        outcome.transcript.final_text.as_deref(),
        Some("First. draft two final tail.")
    );
    let state = state.lock().unwrap();
    assert_eq!(state.replace_calls.len(), 3);
    let inserted_texts: Vec<&str> = state
        .insert_calls
        .iter()
        .map(|(text, _)| text.as_str())
        .collect();
    assert_eq!(inserted_texts, [" draft two final tail."]);
    assert_eq!(state.screen, "First. draft one draft two final tail.");
}

#[test]
fn live_fallback_treats_residual_pending_as_already_inserted_without_duplicating() {
    let (injector, state) = RecordingInjector::new();
    state.lock().unwrap().replace_outcomes =
        VecDeque::from([None, None, Some(AppError::injection("key event lost"))]);
    let mut h = stepped_pipeline_with(
        vec![
            (heard("First.", "en"), None),
            (heard("draft one", "en"), None),
            (heard("draft one more", "en"), None),
            (heard("final tail.", "en"), None),
        ],
        injector,
        None,
        true,
    );
    h.pipeline.start(live_request("en", true)).unwrap();

    h.audio.send(vec![CUT_SAMPLE; 16]).unwrap();
    wait_until(|| state.lock().unwrap().replace_calls.len() == 1);

    h.audio.send(vec![SPEECH_SAMPLE; 16]).unwrap();
    h.audio.send(vec![SILENCE_SAMPLE; 16]).unwrap();
    wait_until(|| state.lock().unwrap().replace_calls.len() == 2);
    assert_eq!(state.lock().unwrap().screen, "First. draft one");

    h.audio.send(vec![SPEECH_SAMPLE; 16]).unwrap();
    h.audio.send(vec![SILENCE_SAMPLE; 16]).unwrap();
    wait_until(|| state.lock().unwrap().replace_calls.len() == 3);

    h.audio.send(vec![SPEECH_SAMPLE; 16]).unwrap();
    let outcome = h.pipeline.finish().unwrap();
    assert_eq!(
        outcome.transcript.final_text.as_deref(),
        Some("First. draft one more final tail.")
    );
    let state = state.lock().unwrap();
    assert_eq!(state.replace_calls.len(), 3);
    let inserted_texts: Vec<&str> = state
        .insert_calls
        .iter()
        .map(|(text, _)| text.as_str())
        .collect();
    assert_eq!(inserted_texts, [" more final tail."]);
    assert_eq!(state.screen, "First. draft one more final tail.");

    let (injector, state) = RecordingInjector::new();
    state.lock().unwrap().replace_outcomes =
        VecDeque::from([None, None, Some(AppError::injection("key event lost"))]);
    let mut h = stepped_pipeline_with(
        vec![
            (heard("Hello.", "en"), None),
            (heard("world", "en"), None),
            (heard("world.", "en"), None),
        ],
        injector,
        None,
        true,
    );
    h.pipeline.start(live_request("en", true)).unwrap();

    h.audio.send(vec![CUT_SAMPLE; 16]).unwrap();
    wait_until(|| state.lock().unwrap().replace_calls.len() == 1);

    h.audio.send(vec![SPEECH_SAMPLE; 16]).unwrap();
    h.audio.send(vec![SILENCE_SAMPLE; 16]).unwrap();
    wait_until(|| state.lock().unwrap().replace_calls.len() == 2);
    assert_eq!(state.lock().unwrap().screen, "Hello. world");

    h.audio.send(vec![CUT_SAMPLE; 16]).unwrap();
    wait_until(|| state.lock().unwrap().insert_calls.len() == 1);

    let outcome = h.pipeline.finish().unwrap();
    assert_eq!(
        outcome.transcript.final_text.as_deref(),
        Some("Hello. world.")
    );
    let state = state.lock().unwrap();
    let inserted_texts: Vec<&str> = state
        .insert_calls
        .iter()
        .map(|(text, _)| text.as_str())
        .collect();
    assert_eq!(inserted_texts, ["."]);
    assert_eq!(state.screen, "Hello. world.");

    let (injector, state) = RecordingInjector::new();
    state.lock().unwrap().replace_outcomes = VecDeque::from([
        None,
        Some(AppError::permission_denied(
            Some(PermissionKind::Accessibility),
            "accessibility revoked",
        )),
    ]);
    let mut h = stepped_pipeline_with(
        vec![(heard("Hello", "en"), None), (heard("world.", "en"), None)],
        injector,
        None,
        true,
    );
    h.pipeline.start(live_request("en", true)).unwrap();

    h.audio.send(vec![SPEECH_SAMPLE; 16]).unwrap();
    h.audio.send(vec![SILENCE_SAMPLE; 16]).unwrap();
    wait_until(|| state.lock().unwrap().replace_calls.len() == 1);
    assert_eq!(state.lock().unwrap().screen, "Hello");

    h.audio.send(vec![SPEECH_SAMPLE; 16]).unwrap();
    let outcome = h.pipeline.finish().unwrap();
    assert_eq!(
        outcome.transcript.final_text.as_deref(),
        Some("Hello world.")
    );
    let state = state.lock().unwrap();
    let inserted_texts: Vec<&str> = state
        .insert_calls
        .iter()
        .map(|(text, _)| text.as_str())
        .collect();
    assert_eq!(inserted_texts, [" world."]);
    assert_eq!(state.screen, "Hello world.");
}

#[test]
fn live_skips_whole_utterance_llm_correction() {
    let tuning = PipelineConfig::bundled().unwrap().correction;

    let llm = RecordingLlm::replying(|_| Ok(vec![Ok(LlmChunk::text("We meet at 12:00."))]));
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
    req.correction = Some(CorrectionRequest::new("Fix typos only.", tuning.clone()));
    h.pipeline.start(req).unwrap();

    h.audio.send(vec![CUT_SAMPLE; 16]).unwrap();
    wait_until(|| state.lock().unwrap().replace_calls.len() == 1);

    h.audio.send(vec![SPEECH_SAMPLE; 16]).unwrap();
    h.audio.send(vec![SILENCE_SAMPLE; 16]).unwrap();
    wait_until(|| state.lock().unwrap().replace_calls.len() == 2);

    let outcome = h.pipeline.finish().unwrap();
    assert!(!outcome.corrected);
    assert!(llm.calls().is_empty());
    assert_eq!(
        outcome.transcript.final_text.as_deref(),
        Some("We meet at noon.")
    );
    assert_eq!(state.lock().unwrap().screen, "We meet at noon.");

    let llm = RecordingLlm::replying(|_| Ok(vec![Ok(LlmChunk::text("Rewritten."))]));
    let (injector, state) = RecordingInjector::new();
    {
        let mut s = state.lock().unwrap();
        s.always_fail_replace = Some(AppError::unsupported("not supported"));
        s.insert_fails = true;
    }
    let mut h = stepped_pipeline_with(
        vec![(heard("We meet at noon.", "en"), None)],
        injector,
        Some(Arc::clone(&llm) as Arc<dyn LlmEngine>),
        true,
    );
    let mut req = live_request("en", true);
    req.correction = Some(CorrectionRequest::new("Fix typos only.", tuning));
    h.pipeline.start(req).unwrap();
    h.audio.send(vec![SPEECH_SAMPLE; 16]).unwrap();
    let outcome = h.pipeline.finish().unwrap();

    assert!(!outcome.corrected);
    assert!(llm.calls().is_empty());
    assert_eq!(
        outcome.transcript.final_text.as_deref(),
        Some("We meet at noon.")
    );
    assert!(outcome.insert.unwrap().fallback_to_clipboard);
    assert_eq!(state.lock().unwrap().copied, ["We meet at noon."]);
}
