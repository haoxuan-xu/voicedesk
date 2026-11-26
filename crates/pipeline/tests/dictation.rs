mod support;

use dictation_types::{AppError, ChineseScript, ErrorKind, InsertMethod, OutputTiming};
use pipeline::{DictationState, PipelineEvent};
use support::{KEPT_SILENCE, Setup, heard, request, wait_until};

#[test]
fn what_was_said_is_cleaned_and_inserted_and_the_pipeline_goes_back_to_idle() {
    let (mut pipeline, log) =
        Setup::saying(vec![heard("Uh, we meet", ""), heard("at noon", "")]).build();
    pipeline.start(request("en", true)).unwrap();
    assert_eq!(pipeline.state(), DictationState::Recording);
    let outcome = pipeline.finish().unwrap();
    assert_eq!(outcome.transcript.raw_text, "Uh, we meet at noon");
    assert_eq!(
        outcome.transcript.final_text.as_deref(),
        Some("We meet at noon")
    );
    let log = log.lock().unwrap();
    assert_eq!(log.inserted.len(), 1);
    assert_eq!(log.inserted[0].0, "We meet at noon");
    let states: Vec<_> = log
        .events
        .iter()
        .filter_map(|e| match e {
            PipelineEvent::StateChanged { to, .. } => Some(*to),
            _ => None,
        })
        .collect();
    use DictationState::*;
    assert_eq!(states, [Recording, Processing, Idle]);
    assert!(matches!(
        log.events.last(),
        Some(PipelineEvent::Completed { .. })
    ));
    assert_eq!(pipeline.state(), Idle);
}

#[test]
fn a_language_filler_goes_only_when_the_text_is_known_to_be_in_its_language() {
    for (detected, spoken, remove, meant) in [
        ("en", "en+de", true, "I think so"),
        ("", "en", true, "I think so"),
        ("", "zh+en", true, "I think so"),
        ("", "en+de", true, "I um think so"),
        ("", "pt+en", true, "I um think so"),
        ("en", "en", false, "I um think so"),
    ] {
        let (mut pipeline, log) = Setup::saying(vec![heard("I um think so", detected)]).build();
        pipeline.start(request(spoken, remove)).unwrap();
        pipeline.finish().unwrap();
        assert_eq!(
            log.lock().unwrap().inserted[0].0,
            meant,
            "{detected} {spoken}"
        );
    }
}

#[test]
fn nothing_is_inserted_when_nothing_was_said() {
    for pieces in [vec![], vec![heard("uh", "")]] {
        let (mut pipeline, log) = Setup::saying(pieces).build();
        pipeline.start(request("en", true)).unwrap();
        let outcome = pipeline.finish().unwrap();
        assert!(outcome.insert.is_none());
        assert!(log.lock().unwrap().inserted.is_empty());
    }
}

#[test]
fn a_recording_cancelled_is_dropped_without_inserting() {
    let (mut pipeline, log) = Setup::saying(vec![heard("hello", "")]).build();
    pipeline.start(request("en", true)).unwrap();
    pipeline.cancel_recording().unwrap();
    assert_eq!(pipeline.state(), DictationState::Idle);
    let log = log.lock().unwrap();
    assert!(log.capture_cancelled && log.inserted.is_empty());
    assert!(matches!(
        log.events.last(),
        Some(PipelineEvent::Cancelled { .. })
    ));
}

#[test]
fn a_dictation_cancelled_before_it_is_processed_inserts_nothing() {
    let (mut pipeline, log) = Setup::saying(vec![heard("hello", "")]).build();
    let cancel = pipeline.cancel_handle();
    pipeline.start(request("en", true)).unwrap();
    cancel.cancel();
    let err = pipeline.finish().unwrap_err();
    assert_eq!(err.kind, ErrorKind::Cancelled);
    assert_eq!(pipeline.state(), DictationState::Idle);
    let log = log.lock().unwrap();
    assert!(log.inserted.is_empty());
    assert!(matches!(
        log.events.last(),
        Some(PipelineEvent::Cancelled { .. })
    ));
    drop(log);
    pipeline
        .start(request("en", true))
        .expect("a new dictation starts uncancelled");
}

#[test]
fn a_recognition_error_fails_the_dictation_and_frees_the_pipeline() {
    let (mut pipeline, log) = Setup::saying(vec![Err(AppError::asr("the model crashed"))]).build();
    pipeline.start(request("en", true)).unwrap();
    assert_eq!(pipeline.finish().unwrap_err().kind, ErrorKind::AsrEngine);
    assert_eq!(pipeline.state(), DictationState::Idle);
    assert!(matches!(
        log.lock().unwrap().events.last(),
        Some(PipelineEvent::Failed { text: None, .. })
    ));
}

#[test]
fn text_that_cannot_be_inserted_is_copied_or_else_comes_back_in_the_failure() {
    for copies in [true, false] {
        let mut setup = Setup::saying(vec![heard("hello", "")]);
        setup.inserts = false;
        setup.copies = copies;
        let (mut pipeline, log) = setup.build();
        pipeline.start(request("en", true)).unwrap();
        assert!(
            pipeline.start(request("en", true)).is_err(),
            "one dictation at a time"
        );
        let result = pipeline.finish();
        let log = log.lock().unwrap();
        if copies {
            assert!(result.unwrap().insert.unwrap().fallback_to_clipboard);
            assert_eq!(log.copied, ["hello"]);
        } else {
            assert!(matches!(
                log.events.last(),
                Some(PipelineEvent::Failed { text: Some(text), .. }) if text == "hello"
            ));
        }
    }
}

#[test]
fn permission_denied_on_insert_is_preserved_whether_or_not_clipboard_copy_works() {
    for copy_error in [
        None,
        Some(AppError::unsupported("no data control protocol")),
    ] {
        let mut setup = Setup::saying(vec![heard("hello", "")]);
        setup.insert_error = Some(AppError::permission_denied(
            Some(dictation_types::PermissionKind::PortalRemoteInput),
            "remote input denied",
        ));
        setup.copy_error = copy_error.clone();
        let (mut pipeline, log) = setup.build();
        pipeline.start(request("en", true)).unwrap();

        let err = pipeline.finish().unwrap_err();
        assert_eq!(
            err.kind,
            ErrorKind::PermissionDenied(Some(dictation_types::PermissionKind::PortalRemoteInput))
        );
        let log = log.lock().unwrap();
        if copy_error.is_none() {
            assert_eq!(log.copied, ["hello"]);
        } else {
            assert!(log.copied.is_empty());
        }
        assert!(matches!(
            log.events.last(),
            Some(PipelineEvent::Failed { error, text: Some(text), .. })
                if error.kind
                    == ErrorKind::PermissionDenied(Some(
                        dictation_types::PermissionKind::PortalRemoteInput
                    ))
                    && text == "hello"
        ));
    }
}

#[test]
fn a_paste_nothing_takes_is_copied_to_the_clipboard() {
    let mut setup = Setup::saying(vec![heard("hello", "")]);
    setup.taken = false;
    let (mut pipeline, log) = setup.build();
    pipeline.start(request("en", true)).unwrap();
    assert!(
        pipeline
            .finish()
            .unwrap()
            .insert
            .unwrap()
            .fallback_to_clipboard
    );
    assert_eq!(log.lock().unwrap().copied, ["hello"]);
}

#[test]
fn an_injector_that_copies_directly_for_self_foreground_is_not_copied_twice() {
    let mut setup = Setup::saying(vec![heard("hello", "")]);
    setup.self_foreground_copied = true;
    let (mut pipeline, log) = setup.build();
    pipeline.start(request("en", true)).unwrap();
    let outcome = pipeline.finish().unwrap().insert.unwrap();
    assert_eq!(outcome.method_used, InsertMethod::CopyOnly);
    assert!(outcome.fallback_to_clipboard);
    assert!(
        log.lock().unwrap().copied.is_empty(),
        "pipeline must not invoke CopyOnly a second time"
    );
}

#[test]
fn a_recording_that_ends_by_itself_says_why_and_keeps_what_was_said() {
    let mut setup = Setup::saying(vec![heard("hello", "")]);
    setup.recording_ends = true;
    let (mut pipeline, log) = setup.build();
    pipeline.start(request("en", true)).unwrap();
    let ended = || {
        log.lock()
            .unwrap()
            .events
            .iter()
            .any(|e| matches!(e, PipelineEvent::RecordingEnded { .. }))
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !ended() && std::time::Instant::now() < deadline {
        std::thread::yield_now();
    }
    assert!(ended());
    pipeline.finish().unwrap();
    assert_eq!(log.lock().unwrap().inserted[0].0, "hello");
}

#[test]
fn speech_is_recognised_while_recording_and_inserted_as_it_goes_when_asked() {
    let mut setup = Setup::saying(vec![heard("Uh, we meet", ""), heard("at noon.", "")]);
    setup.streaming = true;
    let (mut pipeline, log) = setup.build();
    let mut asked = request("en", true);
    asked.output = OutputTiming::WhileSpeaking;
    pipeline.start(asked).unwrap();
    wait_until(|| log.lock().unwrap().inserted.len() == 2);
    assert_eq!(
        pipeline.state(),
        DictationState::Recording,
        "inserted before stopping"
    );
    let outcome = pipeline.finish().unwrap();
    let texts: Vec<String> = log
        .lock()
        .unwrap()
        .inserted
        .iter()
        .map(|i| i.0.clone())
        .collect();
    assert_eq!(texts, ["We meet", " at noon."]);
    assert_eq!(
        outcome.transcript.final_text.as_deref(),
        Some("We meet at noon.")
    );
}

#[test]
fn speech_recognised_while_recording_is_inserted_once_at_the_end_by_default() {
    let mut setup = Setup::saying(vec![heard("We meet", ""), heard("at noon.", "")]);
    setup.streaming = true;
    let (mut pipeline, log) = setup.build();
    pipeline.start(request("en", true)).unwrap();
    wait_until(|| log.lock().unwrap().recognised == 2);
    assert!(
        log.lock().unwrap().inserted.is_empty(),
        "nothing inserted while speaking"
    );
    let outcome = pipeline.finish().unwrap();
    let texts: Vec<String> = log
        .lock()
        .unwrap()
        .inserted
        .iter()
        .map(|i| i.0.clone())
        .collect();
    assert_eq!(texts, ["We meet at noon."]);
    assert_eq!(outcome.transcript.raw_text, "We meet at noon.");
    assert_eq!(outcome.transcript.audio_duration_ms, 2);
}

#[test]
fn speech_after_silence_cut_while_recording_is_all_recognised() {
    let silence = vec![0.0; 16];
    let speech = vec![0.5; 16];
    let mut setup = Setup::saying(vec![heard("hello", "")]);
    setup.heard = Some(vec![silence.clone(), silence, speech.clone()]);
    let (mut pipeline, log) = setup.build();
    pipeline.start(request("en", true)).unwrap();
    wait_until(|| log.lock().unwrap().read == 3);
    let outcome = pipeline.finish().unwrap();
    assert_eq!(outcome.transcript.raw_text, "hello");
    let mut rest = vec![0.0; KEPT_SILENCE];
    rest.extend(speech);
    assert_eq!(log.lock().unwrap().transcribed, [rest]);
}

#[test]
fn stray_space_before_wide_punctuation_is_stripped_in_pipeline_cleanup() {
    for (heard_text, detected, spoken, remove_fillers, expected) in [
        (
            "他受到了新加坡副总理黄根成的欢迎 ，并与……",
            "zh",
            "zh",
            false,
            "他受到了新加坡副总理黄根成的欢迎，并与……",
        ),
        ("当然 ，这个传统……", "zh", "zh", false, "当然，这个传统……"),
        (
            "我用 iPhone ，很好",
            "",
            "zh+en",
            false,
            "我用 iPhone，很好",
        ),
        ("今日は ，", "ja", "ja", false, "今日は，"),
        (
            "当然   ，这个传统\u{3000}。",
            "zh",
            "zh",
            false,
            "当然，这个传统。",
        ),
        (
            "今天用 Python，明天用 Rust。",
            "",
            "zh+en",
            false,
            "今天用 Python，明天用 Rust。",
        ),
        ("Hello, world.", "en", "en", false, "Hello, world."),
        ("Hello , world.", "en", "en", false, "Hello , world."),
        ("我用 iPhone um ？", "en", "zh+en", true, "我用 iPhone？"),
    ] {
        let (mut pipeline, log) = Setup::saying(vec![heard(heard_text, detected)]).build();
        pipeline.start(request(spoken, remove_fillers)).unwrap();
        let outcome = pipeline.finish().unwrap();
        assert_eq!(
            outcome.transcript.final_text.as_deref(),
            Some(expected),
            "{heard_text:?}"
        );
        assert_eq!(
            log.lock().unwrap().inserted[0].0,
            expected,
            "{heard_text:?}"
        );
    }

    let (mut pipeline, log) = Setup::saying(vec![heard("软件很好 ，当然 。", "zh")]).build();
    let mut asked = request("zh", false);
    asked.chinese_script = Some(ChineseScript::TraditionalTaiwan);
    pipeline.start(asked).unwrap();
    let outcome = pipeline.finish().unwrap();
    assert_eq!(
        outcome.transcript.final_text.as_deref(),
        Some("軟件很好，當然。")
    );
    assert_eq!(log.lock().unwrap().inserted[0].0, "軟件很好，當然。");
}
