mod support;

use std::collections::VecDeque;
use std::time::Duration;

use dictation_types::{ErrorKind, ModelId, ProviderId, RequestRoute, StageTimings};
use support::live::{RecordingInjector, live_request};
use support::stepped::{CUT_SAMPLE, SILENCE_SAMPLE, SPEECH_SAMPLE, stepped_pipeline};
use support::streaming::{SessionScript, build_streaming_harness, final_transcript};
use support::{Setup, heard, request, wait_until};

#[test]
fn pipeline_preserves_asr_routes_and_records_stage_timings() {
    let mut piece = heard("Hello world", "en").unwrap();
    let route = RequestRoute::local(
        "asr",
        ProviderId::new("sherpa-onnx/sense-voice"),
        Some(ModelId::new("sense-voice")),
    );
    piece.add_route(route.clone());
    let mut asr_timings = StageTimings::default();
    asr_timings.record("model_load", 45);
    asr_timings.record("asr", 120);
    piece = piece.with_timings(asr_timings);

    let (mut pipeline, _log) = Setup::saying(vec![Ok(piece)]).build();
    pipeline.start(request("en", false)).unwrap();
    let outcome = pipeline.finish().unwrap();

    assert_eq!(outcome.transcript.request_routes, vec![route]);
    assert_eq!(outcome.transcript.timings.get("model_load"), Some(45));
    assert_eq!(outcome.transcript.timings.get("asr"), Some(120));
    assert!(outcome.transcript.timings.get("clean").is_some());
    assert!(outcome.transcript.timings.get("insert").is_some());
    assert!(outcome.transcript.timings.total_ms.is_some());
}

#[test]
fn streaming_pipeline_preserves_routes_fallback_and_stage_timings() {
    let mut reply = final_transcript(&["Streaming", "trace."]);
    let route = RequestRoute::remote(
        "asr",
        ProviderId::new("cloud-asr/nova"),
        Some(ModelId::new("nova")),
        "wss://example.invalid/ws",
    );
    reply.add_route(route.clone());
    reply.used_fallback = true;
    reply.primary_failure_kind = Some(ErrorKind::Network);
    let mut timings = StageTimings::default();
    timings.record("asr", 95);
    reply = reply.with_timings(timings);

    let (injector, _inj_state) = RecordingInjector::new();
    let mut h = build_streaming_harness(
        vec![SessionScript {
            push_replies: VecDeque::from([None]),
            poll_replies: VecDeque::new(),
            final_reply: reply,
        }],
        None,
        injector,
    );
    h.pipeline.start(live_request("en", false)).unwrap();
    h.audio.send(vec![0.2; 320]).unwrap();
    let outcome = h.pipeline.finish().unwrap();

    assert_eq!(outcome.transcript.request_routes, vec![route]);
    assert!(outcome.transcript.used_fallback);
    assert_eq!(
        outcome.transcript.primary_failure_kind,
        Some(ErrorKind::Network)
    );
    assert_eq!(outcome.transcript.timings.get("asr"), Some(95));
    assert!(outcome.transcript.timings.get("clean").is_some());
    assert!(outcome.transcript.timings.get("insert").is_some());
    assert!(outcome.transcript.timings.total_ms.is_some());
}

#[test]
fn replaced_ahead_preview_retains_model_load_and_asr_timings() {
    let route = RequestRoute::local(
        "asr",
        ProviderId::new("sherpa-onnx/sense-voice"),
        Some(ModelId::new("sense-voice")),
    );

    let mut first_ahead = heard("hello", "en").unwrap();
    first_ahead.add_route(route.clone());
    let mut first_timings = StageTimings::default();
    first_timings.record("model_load", 85);
    first_timings.record("asr", 40);
    first_ahead = first_ahead.with_timings(first_timings);

    let mut second_ahead = heard("hello world", "en").unwrap();
    second_ahead.add_route(route.clone());
    let mut second_timings = StageTimings::default();
    second_timings.record("asr", 55);
    second_ahead = second_ahead.with_timings(second_timings);

    let mut h = stepped_pipeline(vec![(Ok(first_ahead), None), (Ok(second_ahead), None)]);
    let mut req = live_request("en", false);
    req.pause_check_ms = 1;
    req.partial.ahead_interval_ms = 1;
    h.pipeline.start(req).unwrap();

    h.audio.send(vec![SPEECH_SAMPLE; 16]).unwrap();
    h.audio.send(vec![SILENCE_SAMPLE; 16]).unwrap();
    wait_until(|| *h.calls.lock().unwrap() >= 1);

    std::thread::sleep(Duration::from_millis(10));
    h.audio.send(vec![SPEECH_SAMPLE; 16]).unwrap();
    h.audio.send(vec![SILENCE_SAMPLE; 16]).unwrap();
    wait_until(|| *h.calls.lock().unwrap() >= 2);

    let outcome = h.pipeline.finish().unwrap();
    assert_eq!(
        outcome.transcript.final_text.as_deref(),
        Some("hello world")
    );
    assert_eq!(
        outcome.transcript.timings.get("model_load"),
        Some(85),
        "model_load timing from the replaced ahead preview must not be lost"
    );
    assert_eq!(
        outcome.transcript.timings.get("asr"),
        Some(95),
        "asr timings from both previews must accumulate"
    );
}

#[test]
fn unconsumed_ahead_preview_before_cut_retains_model_load_timing() {
    let route = RequestRoute::local(
        "asr",
        ProviderId::new("sherpa-onnx/sense-voice"),
        Some(ModelId::new("sense-voice")),
    );

    let mut preview = heard("draft", "en").unwrap();
    preview.add_route(route.clone());
    let mut preview_timings = StageTimings::default();
    preview_timings.record("model_load", 70);
    preview_timings.record("asr", 30);
    preview = preview.with_timings(preview_timings);

    let mut cut_final = heard("draft complete", "en").unwrap();
    cut_final.add_route(route);
    let mut cut_timings = StageTimings::default();
    cut_timings.record("asr", 45);
    cut_final = cut_final.with_timings(cut_timings);

    let mut h = stepped_pipeline(vec![(Ok(preview), None), (Ok(cut_final), None)]);
    let mut req = live_request("en", false);
    req.pause_check_ms = 1;
    req.partial.ahead_interval_ms = 5_000;
    h.pipeline.start(req).unwrap();

    h.audio.send(vec![SPEECH_SAMPLE; 16]).unwrap();
    h.audio.send(vec![SILENCE_SAMPLE; 16]).unwrap();
    wait_until(|| *h.calls.lock().unwrap() >= 1);

    let mut second = vec![SPEECH_SAMPLE; 16];
    second.push(CUT_SAMPLE);
    h.audio.send(second).unwrap();
    wait_until(|| *h.calls.lock().unwrap() >= 2);

    let outcome = h.pipeline.finish().unwrap();
    assert_eq!(
        outcome.transcript.final_text.as_deref(),
        Some("draft complete")
    );
    assert_eq!(outcome.transcript.timings.get("model_load"), Some(70));
    assert_eq!(outcome.transcript.timings.get("asr"), Some(75));
}
