mod support;

use std::collections::VecDeque;

use dictation_types::{AppError, AudioChunk, ErrorKind};
use pipeline::PipelineEvent;
use support::live::RecordingInjector;
use support::streaming::{SessionScript, build_streaming_harness, final_transcript};
use support::{Setup, heard, request, wait_until};

#[test]
fn keeps_complete_audio_across_pause_cuts_when_requested() {
    let chunk_one = vec![0.25; 16];
    let chunk_two = vec![-0.5; 16];
    let mut setup = Setup::saying(vec![heard("First", ""), heard("second", "")]);
    setup.streaming = true;
    let (mut pipeline, log) = setup.build();
    let mut req = request("en", false);
    req.keep_audio = true;

    pipeline.start(req).unwrap();
    wait_until(|| log.lock().unwrap().recognised >= 2);
    let outcome = pipeline.finish().unwrap();

    let recorded = outcome
        .recorded_audio
        .as_ref()
        .expect("complete recording must be returned");
    assert_eq!(recorded.sample_rate_hz, 16_000);
    assert_eq!(recorded.channels, 1);
    assert_eq!(recorded.samples.len(), 32);

    let mut setup = Setup::saying(vec![heard("Part one", ""), heard("part two", "")]);
    setup.heard = Some(vec![chunk_one.clone(), vec![0.0; 32], chunk_two.clone()]);
    let (mut pipeline, log) = setup.build();
    let mut req = request("en", false);
    req.keep_audio = true;
    pipeline.start(req).unwrap();
    wait_until(|| log.lock().unwrap().read >= 3);
    let outcome = pipeline.finish().unwrap();

    let mut expected = Vec::new();
    expected.extend_from_slice(&chunk_one);
    expected.extend_from_slice(&[0.0; 32]);
    expected.extend_from_slice(&chunk_two);
    assert_eq!(
        outcome.recorded_audio.as_deref(),
        Some(&AudioChunk::new(expected, 16_000, 1))
    );
}

#[test]
fn omits_recorded_audio_when_keep_audio_is_false() {
    let (mut pipeline, _) = Setup::saying(vec![heard("hello", "")]).build();
    let mut req = request("en", false);
    req.keep_audio = false;

    pipeline.start(req).unwrap();
    let outcome = pipeline.finish().unwrap();
    assert_eq!(outcome.recorded_audio, None);
}

#[test]
fn drops_recorded_audio_when_cancelled_or_recognition_fails() {
    let (mut pipeline, log) = Setup::saying(vec![heard("hello", "")]).build();
    let mut req = request("en", false);
    req.keep_audio = true;
    pipeline.start(req).unwrap();
    pipeline.cancel_recording().unwrap();
    assert!(
        log.lock()
            .unwrap()
            .events
            .iter()
            .all(|e| !matches!(e, PipelineEvent::Completed { .. }))
    );

    let (mut pipeline, log) = Setup::saying(vec![Err(AppError::asr("model failed"))]).build();
    let mut req = request("en", false);
    req.keep_audio = true;
    pipeline.start(req).unwrap();
    let err = pipeline.finish().unwrap_err();
    assert_eq!(err.kind, ErrorKind::AsrEngine);
    assert!(
        log.lock()
            .unwrap()
            .events
            .iter()
            .all(|e| !matches!(e, PipelineEvent::Completed { .. }))
    );
}

#[test]
fn keeps_complete_audio_in_streaming_asr_mode_when_requested() {
    let (injector, _) = RecordingInjector::new();
    let mut harness = build_streaming_harness(
        vec![SessionScript {
            push_replies: VecDeque::from([None, None]),
            poll_replies: VecDeque::new(),
            final_reply: final_transcript(&["Streamed speech"]),
        }],
        None,
        injector,
    );
    let mut req = request("en", false);
    req.keep_audio = true;

    let first = vec![0.25; 16];
    let second = vec![-0.75; 16];
    harness.pipeline.start(req).unwrap();
    harness.audio.send(first.clone()).unwrap();
    harness.audio.send(second.clone()).unwrap();
    wait_until(|| {
        harness
            .state
            .pushed_per_session
            .lock()
            .unwrap()
            .first()
            .copied()
            .unwrap_or(0)
            >= 32
    });
    let outcome = harness.pipeline.finish().unwrap();

    let mut expected = Vec::new();
    expected.extend_from_slice(&first);
    expected.extend_from_slice(&second);
    assert_eq!(
        outcome.recorded_audio.as_deref(),
        Some(&AudioChunk::new(expected, 16_000, 1))
    );
}
