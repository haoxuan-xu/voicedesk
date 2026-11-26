mod asr_fallback {
    mod language_filtering;
    mod streaming;
    pub(crate) mod support;
    mod worker_fallback;
}

use std::sync::Arc;

use dictation_api::{AsrEngine, Clock};
use dictation_types::{AppError, AsrCaps, ErrorKind, Language, ModelId, ProviderId, RequestRoute};
use runtime::{FallbackAsrEngine, RuntimeConfig, STAGE_ASR, STAGE_ASR_FALLBACK};

use asr_fallback::support::{
    FakeClock, ScriptedEngine, SessionPlan, config, opts, succeed, succeed_with_route,
};

#[test]
fn construction_validates_engines_config_and_sample_rate() {
    let clock = Arc::new(FakeClock::new(1_000));
    let err = FallbackAsrEngine::new(
        Vec::new(),
        Arc::clone(&clock) as Arc<dyn Clock>,
        config(3, 60_000),
    )
    .err()
    .expect("empty engine list must fail");
    assert_eq!(err.kind, ErrorKind::Validation);

    let e1 = ScriptedEngine::new("e1", true, succeed("a"));
    let err = FallbackAsrEngine::new(
        vec![e1.as_dyn()],
        Arc::clone(&clock) as Arc<dyn Clock>,
        config(0, 60_000),
    )
    .err()
    .expect("zero threshold must fail");
    assert_eq!(err.kind, ErrorKind::Validation);

    let err = FallbackAsrEngine::new(
        vec![e1.as_dyn()],
        Arc::clone(&clock) as Arc<dyn Clock>,
        config(3, 0),
    )
    .err()
    .expect("zero skip duration must fail");
    assert_eq!(err.kind, ErrorKind::Validation);

    let caps_48k = AsrCaps::new(vec![Language::parse("en").unwrap()], 48_000, true);
    let e2 = ScriptedEngine::with_caps("e2", caps_48k, succeed("b"));
    let err = FallbackAsrEngine::new(vec![e1.as_dyn(), e2.as_dyn()], clock, config(3, 60_000))
        .err()
        .expect("mismatched sample rate must fail");
    assert_eq!(err.kind, ErrorKind::Validation);
}

#[test]
fn capabilities_use_caller_order_shortest_duration_limit_and_honest_locality() {
    let mut cloud_caps = AsrCaps::new(vec![Language::parse("en").unwrap()], 16_000, false);
    cloud_caps.max_duration_secs = None;
    let mut local_caps = AsrCaps::new(vec![Language::parse("en").unwrap()], 16_000, true);
    local_caps.max_duration_secs = Some(30);

    let cloud = ScriptedEngine::with_caps("cloud-a", cloud_caps, succeed("cloud"));
    let local = ScriptedEngine::with_caps("local-b", local_caps, succeed("local"));
    let clock = Arc::new(FakeClock::new(1_000));
    let bundled = RuntimeConfig::bundled().unwrap().asr_fallback;

    let composite =
        FallbackAsrEngine::new(vec![cloud.as_dyn(), local.as_dyn()], clock, bundled).unwrap();
    assert_eq!(composite.id(), ProviderId::new("cloud-a"));
    let caps = composite.capabilities();
    assert_eq!(caps.max_duration_secs, Some(30));
    assert!(!caps.operates_locally);
}

#[test]
fn retryable_failure_in_transcribe_switches_to_next_engine_and_records_routes() {
    let cloud = ScriptedEngine::new(
        "cloud-a",
        false,
        SessionPlan::FailFinish(AppError::network("down")),
    );
    let local_route = RequestRoute::local(
        STAGE_ASR,
        ProviderId::new("local-b"),
        Some(ModelId::new("local-m")),
    );
    let local = ScriptedEngine::new(
        "local-b",
        true,
        succeed_with_route("from local", local_route.clone()),
    );
    let clock = Arc::new(FakeClock::new(1_000));

    let engine = FallbackAsrEngine::new(
        vec![cloud.as_dyn(), local.as_dyn()],
        clock,
        config(3, 60_000),
    )
    .unwrap();

    let audio = [0.25_f32, -0.25, 0.5];
    let transcript = engine.transcribe(&audio, opts()).unwrap();
    assert_eq!(transcript.raw_text, "from local");
    assert_eq!(cloud.transcribe_calls(), 1);
    assert_eq!(local.transcribe_calls(), 1);
    assert_eq!(local.received_samples(), vec![audio.to_vec()]);

    assert_eq!(transcript.request_routes.len(), 2);
    assert_eq!(transcript.request_routes[0].stage, STAGE_ASR_FALLBACK);
    assert_eq!(
        transcript.request_routes[0].provider_id,
        ProviderId::new("cloud-a")
    );
    assert!(!transcript.request_routes[0].is_local());
    assert_eq!(transcript.request_routes[1], local_route);
}

#[test]
fn primary_success_preserves_its_own_route_without_duplicating() {
    let remote_route = RequestRoute::remote(
        STAGE_ASR,
        ProviderId::new("cloud-a"),
        Some(ModelId::new("cloud-m")),
        "wss://speech.invalid/ws",
    );
    let cloud = ScriptedEngine::new(
        "cloud-a",
        false,
        succeed_with_route("from cloud", remote_route.clone()),
    );
    let local = ScriptedEngine::new("local-b", true, succeed("unused"));
    let clock = Arc::new(FakeClock::new(1_000));

    let engine = FallbackAsrEngine::new(
        vec![cloud.as_dyn(), local.as_dyn()],
        clock,
        config(3, 60_000),
    )
    .unwrap();

    let transcript = engine.transcribe(&[0.1], opts()).unwrap();
    assert_eq!(transcript.raw_text, "from cloud");
    assert_eq!(local.transcribe_calls(), 0);
    assert_eq!(transcript.request_routes, vec![remote_route]);
}

#[test]
fn chain_of_three_engines_records_every_switch_in_order() {
    let e1 = ScriptedEngine::new(
        "e1",
        false,
        SessionPlan::FailFinish(AppError::timeout("t1")),
    );
    let e2 = ScriptedEngine::new(
        "e2",
        false,
        SessionPlan::FailFinish(AppError::rate_limited("t2")),
    );
    let e3 = ScriptedEngine::new("e3", true, succeed("third"));
    let clock = Arc::new(FakeClock::new(1_000));

    let engine = FallbackAsrEngine::new(
        vec![e1.as_dyn(), e2.as_dyn(), e3.as_dyn()],
        clock,
        config(3, 60_000),
    )
    .unwrap();

    let transcript = engine.transcribe(&[0.1, 0.2], opts()).unwrap();
    assert_eq!(transcript.raw_text, "third");
    let summary: Vec<(&str, &str)> = transcript
        .request_routes
        .iter()
        .map(|route| (route.stage.as_str(), route.provider_id.as_str()))
        .collect();
    assert_eq!(
        summary,
        vec![
            (STAGE_ASR_FALLBACK, "e1"),
            (STAGE_ASR_FALLBACK, "e2"),
            (STAGE_ASR, "e3"),
        ]
    );
}

#[test]
fn non_retryable_and_cancelled_errors_return_immediately_without_switching() {
    let e1 = ScriptedEngine::new("e1", false, succeed("unused"));
    let e2 = ScriptedEngine::new("e2", true, succeed("backup"));
    let clock = Arc::new(FakeClock::new(1_000));

    let engine =
        FallbackAsrEngine::new(vec![e1.as_dyn(), e2.as_dyn()], clock, config(1, 60_000)).unwrap();

    e1.queue(SessionPlan::FailFinish(AppError::validation("bad input")));
    let err = engine.transcribe(&[0.1], opts()).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Validation);
    assert_eq!(e2.transcribe_calls(), 0);

    e1.queue(SessionPlan::FailFinish(
        AppError::cancelled("stopped").with_retryable(true),
    ));
    let err = engine.transcribe(&[0.1], opts()).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Cancelled);
    assert_eq!(e2.transcribe_calls(), 0);

    e1.queue(SessionPlan::FailStart(AppError::unsupported("bad lang")));
    assert_eq!(
        engine.start(opts()).err().unwrap().kind,
        ErrorKind::Unsupported
    );
    assert_eq!(e2.start_calls(), 0);

    e1.queue(SessionPlan::FailPush {
        fail_on_call: 1,
        err: AppError::validation("too long"),
    });
    let mut session = engine.start(opts()).unwrap();
    assert_eq!(
        session.push_audio(&[0.1]).unwrap_err().kind,
        ErrorKind::Validation
    );
    assert_eq!(e2.start_calls(), 0);
    session.cancel().unwrap();

    e1.queue(SessionPlan::FailFinish(AppError::asr("model corrupt")));
    let mut session = engine.start(opts()).unwrap();
    session.push_audio(&[0.1]).unwrap();
    assert_eq!(session.finish().unwrap_err().kind, ErrorKind::AsrEngine);
    assert_eq!(e2.start_calls(), 0);

    e1.queue(succeed("still primary"));
    let transcript = engine.transcribe(&[0.1], opts()).unwrap();
    assert_eq!(transcript.raw_text, "still primary");
    assert_eq!(e2.transcribe_calls(), 0);
}

#[test]
fn consecutive_failures_skip_engine_until_skip_duration_elapses_and_then_retry() {
    let e1 = ScriptedEngine::new(
        "e1",
        false,
        SessionPlan::FailFinish(AppError::network("net")),
    );
    let e2 = ScriptedEngine::new("e2", true, succeed("local"));
    let clock = Arc::new(FakeClock::new(10_000));

    let engine = FallbackAsrEngine::new(
        vec![e1.as_dyn(), e2.as_dyn()],
        Arc::clone(&clock) as Arc<dyn Clock>,
        config(3, 60_000),
    )
    .unwrap();

    let _ = engine.transcribe(&[0.1], opts()).unwrap();
    let _ = engine.transcribe(&[0.1], opts()).unwrap();
    e1.queue(succeed("briefly ok"));
    assert_eq!(
        engine.transcribe(&[0.1], opts()).unwrap().raw_text,
        "briefly ok"
    );
    assert_eq!(e1.transcribe_calls(), 3);

    for expected_e1_calls in 4..=6 {
        let t = engine.transcribe(&[0.1], opts()).unwrap();
        assert_eq!(t.raw_text, "local");
        assert_eq!(e1.transcribe_calls(), expected_e1_calls);
        assert_eq!(t.request_routes.len(), 2);
        assert_eq!(t.request_routes[0].stage, STAGE_ASR_FALLBACK);
        assert_eq!(t.request_routes[1].provider_id, ProviderId::new("e2"));
    }

    clock.advance(59_999);
    let t = engine.transcribe(&[0.1], opts()).unwrap();
    assert_eq!(t.raw_text, "local");
    assert_eq!(e1.transcribe_calls(), 6, "e1 must be skipped before expiry");
    assert_eq!(t.request_routes.len(), 1);
    assert_eq!(t.request_routes[0].stage, STAGE_ASR);
    assert_eq!(t.request_routes[0].provider_id, ProviderId::new("e2"));

    e2.queue(SessionPlan::FailFinish(AppError::timeout("e2 down")));
    let err = engine.transcribe(&[0.1], opts()).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Timeout);
    assert_eq!(err.message, "e2 down");
    assert_eq!(e1.transcribe_calls(), 6);

    clock.advance(1);
    let t = engine.transcribe(&[0.1], opts()).unwrap();
    assert_eq!(t.raw_text, "local");
    assert_eq!(
        e1.transcribe_calls(),
        7,
        "e1 must be retried once skip duration elapses"
    );

    clock.advance(1_000);
    let t = engine.transcribe(&[0.1], opts()).unwrap();
    assert_eq!(t.raw_text, "local");
    assert_eq!(
        e1.transcribe_calls(),
        7,
        "failed probe re-enters skip window immediately"
    );

    clock.advance(59_000);
    e1.queue(succeed("recovered"));
    let t = engine.transcribe(&[0.1], opts()).unwrap();
    assert_eq!(t.raw_text, "recovered");
    assert_eq!(e1.transcribe_calls(), 8);
    assert_eq!(t.request_routes.len(), 1);
    assert_eq!(t.request_routes[0].stage, STAGE_ASR);
    assert_eq!(t.request_routes[0].provider_id, ProviderId::new("e1"));

    let _ = engine.transcribe(&[0.1], opts()).unwrap();
    let _ = engine.transcribe(&[0.1], opts()).unwrap();
    assert_eq!(e1.transcribe_calls(), 10);
}

#[test]
fn authentication_failed_never_falls_back_or_counts_toward_skip_even_if_retryable() {
    let e1 = ScriptedEngine::new(
        "cloud-primary",
        false,
        SessionPlan::FailFinish(AppError::authentication_failed("bad key").with_retryable(true)),
    );
    let e2 = ScriptedEngine::new("local-backup", true, succeed("backup"));
    let clock = Arc::new(FakeClock::new(1_000));

    let engine =
        FallbackAsrEngine::new(vec![e1.as_dyn(), e2.as_dyn()], clock, config(1, 60_000)).unwrap();

    let err = engine.transcribe(&[0.1], opts()).unwrap_err();
    assert_eq!(err.kind, ErrorKind::AuthenticationFailed);
    assert_eq!(e2.transcribe_calls(), 0);

    e1.queue(SessionPlan::FailStart(
        AppError::authentication_failed("bad key on connect").with_retryable(true),
    ));
    assert_eq!(
        engine.start(opts()).err().unwrap().kind,
        ErrorKind::AuthenticationFailed
    );
    assert_eq!(e2.start_calls(), 0);

    e1.queue(succeed("key fixed"));
    let transcript = engine.transcribe(&[0.1], opts()).unwrap();
    assert_eq!(transcript.raw_text, "key fixed");
    assert_eq!(e2.transcribe_calls(), 0);
}

#[test]
fn all_engines_failing_returns_the_last_error() {
    let e1 = ScriptedEngine::new(
        "e1",
        false,
        SessionPlan::FailFinish(AppError::network("err-1")),
    );
    let e2 = ScriptedEngine::new(
        "e2",
        false,
        SessionPlan::FailFinish(AppError::timeout("err-2")),
    );
    let e3 = ScriptedEngine::new(
        "e3",
        true,
        SessionPlan::FailFinish(AppError::rate_limited("err-3")),
    );
    let clock = Arc::new(FakeClock::new(1_000));

    let engine = FallbackAsrEngine::new(
        vec![e1.as_dyn(), e2.as_dyn(), e3.as_dyn()],
        Arc::clone(&clock) as Arc<dyn Clock>,
        config(1, 60_000),
    )
    .unwrap();

    let err = engine.transcribe(&[0.1], opts()).unwrap_err();
    assert_eq!(err.kind, ErrorKind::RateLimited);
    assert_eq!(err.message, "err-3");

    let err = engine.transcribe(&[0.1], opts()).unwrap_err();
    assert_eq!(err.kind, ErrorKind::RateLimited);
    assert_eq!(err.message, "err-3");
    assert_eq!(e1.transcribe_calls(), 2);
    assert_eq!(e2.transcribe_calls(), 2);
    assert_eq!(e3.transcribe_calls(), 2);

    let mut session = engine.start(opts()).unwrap();
    session.push_audio(&[0.2]).unwrap();
    let err = session.finish().unwrap_err();
    assert_eq!(err.kind, ErrorKind::RateLimited);
    assert_eq!(err.message, "err-3");
}

#[test]
fn single_engine_behaves_identically_to_using_it_directly() {
    let bare_route = RequestRoute::local(
        STAGE_ASR,
        ProviderId::new("solo"),
        Some(ModelId::new("solo-model")),
    );
    let mut solo_caps = AsrCaps::new(vec![Language::parse("ja").unwrap()], 16_000, true);
    solo_caps.max_duration_secs = Some(45);
    solo_caps.supports_hotwords = true;

    let bare = ScriptedEngine::with_caps(
        "solo",
        solo_caps.clone(),
        succeed_with_route("hello", bare_route.clone()),
    );
    let wrapped_inner =
        ScriptedEngine::with_caps("solo", solo_caps, succeed_with_route("hello", bare_route));
    let clock = Arc::new(FakeClock::new(1_000));
    let composite =
        FallbackAsrEngine::new(vec![wrapped_inner.as_dyn()], clock, config(1, 60_000)).unwrap();

    assert_eq!(composite.id(), bare.id());
    assert_eq!(composite.capabilities(), bare.capabilities());

    bare.queue(succeed("no-route"));
    wrapped_inner.queue(succeed("no-route"));
    assert_eq!(
        composite.transcribe(&[0.1], opts()).unwrap(),
        bare.transcribe(&[0.1], opts()).unwrap(),
    );

    for _ in 0..3 {
        wrapped_inner.queue(SessionPlan::FailFinish(AppError::network("transient")));
        let err = composite.transcribe(&[0.1], opts()).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Network);
    }
    assert_eq!(wrapped_inner.transcribe_calls(), 4);

    composite.interrupt();
    assert_eq!(wrapped_inner.interrupt_calls(), 1);

    let mut session = composite.start(opts()).unwrap();
    session.cancel().unwrap();
    assert_eq!(wrapped_inner.cancel_calls(), 1);
}

#[test]
fn same_engine_models_track_skip_windows_and_routes_independently() {
    let model_a = ScriptedEngine::new(
        "local-engine",
        true,
        SessionPlan::FailFinish(AppError::asr("model 0.6B failed").with_retryable(true)),
    );
    let model_b = ScriptedEngine::new("local-engine", true, succeed("from local 1.7B"));
    let clock = Arc::new(FakeClock::new(1_000));

    let composite = FallbackAsrEngine::new_with_model_ids(
        vec![
            (ModelId::new("qwen3-asr-0.6b-int8"), model_a.as_dyn()),
            (ModelId::new("qwen3-asr-1.7b-q8-0"), model_b.as_dyn()),
        ],
        Arc::clone(&clock) as Arc<dyn Clock>,
        config(2, 60_000),
    )
    .unwrap();

    let t1 = composite.transcribe(&[0.1], opts()).unwrap();
    assert_eq!(t1.raw_text, "from local 1.7B");
    assert_eq!(t1.request_routes.len(), 2);
    assert_eq!(t1.request_routes[0].stage, STAGE_ASR_FALLBACK);
    assert_eq!(
        t1.request_routes[0].model_id,
        Some(ModelId::new("qwen3-asr-0.6b-int8"))
    );
    assert_eq!(t1.request_routes[1].stage, STAGE_ASR);
    assert_eq!(
        t1.request_routes[1].model_id,
        Some(ModelId::new("qwen3-asr-1.7b-q8-0"))
    );

    model_a.queue(SessionPlan::FailFinish(
        AppError::asr("model 0.6B failed again").with_retryable(true),
    ));
    let t2 = composite.transcribe(&[0.1], opts()).unwrap();
    assert_eq!(t2.raw_text, "from local 1.7B");
    assert_eq!(model_a.transcribe_calls(), 2);
    assert_eq!(model_b.transcribe_calls(), 2);

    let t3 = composite.transcribe(&[0.1], opts()).unwrap();
    assert_eq!(t3.raw_text, "from local 1.7B");
    assert_eq!(model_a.transcribe_calls(), 2);
    assert_eq!(model_b.transcribe_calls(), 3);

    clock.advance(60_000);
    model_a.queue(SessionPlan::FailFinish(
        AppError::authentication_failed("rejected").with_retryable(true),
    ));
    assert_eq!(
        composite.transcribe(&[0.1], opts()).unwrap_err().kind,
        ErrorKind::AuthenticationFailed
    );
    assert_eq!(model_a.transcribe_calls(), 3);
    assert_eq!(model_b.transcribe_calls(), 3);

    model_a.queue(SessionPlan::FailFinish(
        AppError::cancelled("stopped").with_retryable(true),
    ));
    assert_eq!(
        composite.transcribe(&[0.1], opts()).unwrap_err().kind,
        ErrorKind::Cancelled
    );
    assert_eq!(model_a.transcribe_calls(), 4);
    assert_eq!(model_b.transcribe_calls(), 3);
}

#[test]
fn fallback_records_used_fallback_and_primary_failure_kind_including_skip_window() {
    let e1 = ScriptedEngine::new(
        "cloud/primary-model",
        false,
        SessionPlan::FailFinish(AppError::timeout("primary timed out")),
    );
    let e2 = ScriptedEngine::new("local/backup-model", true, succeed("from backup"));
    let clock = Arc::new(FakeClock::new(10_000));
    let engine = FallbackAsrEngine::new(
        vec![e1.as_dyn(), e2.as_dyn()],
        Arc::clone(&clock) as Arc<dyn Clock>,
        config(1, 60_000),
    )
    .unwrap();

    let first = engine.transcribe(&[0.1], opts()).unwrap();
    assert!(first.used_fallback);
    assert_eq!(first.primary_failure_kind, Some(ErrorKind::Timeout));

    clock.advance(5_000);
    let skipped = engine.transcribe(&[0.1], opts()).unwrap();
    assert!(skipped.used_fallback);
    assert_eq!(skipped.primary_failure_kind, Some(ErrorKind::Timeout));

    clock.advance(60_000);
    e1.queue(succeed("from primary"));
    let recovered = engine.transcribe(&[0.1], opts()).unwrap();
    assert!(!recovered.used_fallback);
    assert_eq!(recovered.primary_failure_kind, None);
}
