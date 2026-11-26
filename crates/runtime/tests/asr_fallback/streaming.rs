use std::sync::Arc;
use std::thread;

use dictation_api::{AsrEngine, Clock};
use dictation_types::{AppError, ErrorKind, ModelId, ProviderId, RequestRoute};
use runtime::{FallbackAsrEngine, STAGE_ASR, STAGE_ASR_FALLBACK};

use super::support::{FakeClock, Gate, ScriptedEngine, SessionPlan, config, opts, succeed};

#[test]
fn streaming_session_replays_buffered_audio_on_push_and_finish_fallback() {
    let e1 = ScriptedEngine::new(
        "cloud-1",
        false,
        SessionPlan::FailPush {
            fail_on_call: 2,
            err: AppError::network("dropped mid-stream"),
        },
    );
    let e2 = ScriptedEngine::new(
        "local-2",
        true,
        SessionPlan::Succeed {
            text: "complete phrase".to_owned(),
            route: Some(RequestRoute::local(
                STAGE_ASR,
                ProviderId::new("local-2"),
                Some(ModelId::new("local-m")),
            )),
            partial_on_push: Some("partial after replay".to_owned()),
        },
    );
    let clock = Arc::new(FakeClock::new(1_000));
    let engine = FallbackAsrEngine::new(
        vec![e1.as_dyn(), e2.as_dyn()],
        Arc::clone(&clock) as Arc<dyn Clock>,
        config(3, 60_000),
    )
    .unwrap();

    let mut session = engine.start(opts()).unwrap();
    assert!(session.push_audio(&[0.1, 0.2]).unwrap().is_none());
    let partial = session
        .push_audio(&[0.3, 0.4])
        .unwrap()
        .expect("replayed push returns partial from e2");
    assert_eq!(partial.raw_text, "partial after replay");
    assert_eq!(partial.request_routes.len(), 2);
    assert_eq!(partial.request_routes[0].stage, STAGE_ASR_FALLBACK);
    assert_eq!(
        partial.request_routes[1].provider_id,
        ProviderId::new("local-2")
    );
    assert_eq!(
        e1.cancel_calls(),
        1,
        "failed session must be cancelled before switching"
    );

    let snapshot = session.partial_transcript().unwrap().unwrap();
    assert_eq!(snapshot.request_routes.len(), 2);

    let _ = session.push_audio(&[0.5, 0.6]).unwrap();
    let final_transcript = session.finish().unwrap();
    assert_eq!(final_transcript.raw_text, "complete phrase");
    assert_eq!(
        e2.received_samples(),
        vec![vec![0.1, 0.2, 0.3, 0.4, 0.5, 0.6]]
    );
    assert_eq!(final_transcript.request_routes.len(), 2);
    assert_eq!(
        final_transcript.request_routes[0].provider_id,
        ProviderId::new("cloud-1")
    );
    assert_eq!(
        final_transcript.request_routes[1].provider_id,
        ProviderId::new("local-2")
    );

    let f1 = ScriptedEngine::new(
        "cloud-f1",
        false,
        SessionPlan::FailFinish(AppError::timeout("fin")),
    );
    let f2 = ScriptedEngine::new("local-f2", true, succeed("finished on backup"));
    let engine2 =
        FallbackAsrEngine::new(vec![f1.as_dyn(), f2.as_dyn()], clock, config(3, 60_000)).unwrap();

    let mut session = engine2.start(opts()).unwrap();
    session.push_audio(&[0.2, 0.4]).unwrap();
    session.push_audio(&[0.6]).unwrap();
    let transcript = session.finish().unwrap();
    assert_eq!(transcript.raw_text, "finished on backup");
    assert_eq!(f1.cancel_calls(), 1);
    assert_eq!(f2.received_samples(), vec![vec![0.2, 0.4, 0.6]]);
    assert_eq!(transcript.request_routes.len(), 2);
    assert_eq!(transcript.request_routes[0].stage, STAGE_ASR_FALLBACK);
    assert_eq!(
        transcript.request_routes[1].provider_id,
        ProviderId::new("local-f2")
    );
}

#[test]
fn streaming_start_failure_and_session_cancel_forward_to_active_engine() {
    let e1 = ScriptedEngine::new(
        "e1",
        false,
        SessionPlan::FailStart(AppError::network("connect")),
    );
    let e2 = ScriptedEngine::new("e2", true, succeed("e2"));
    let clock = Arc::new(FakeClock::new(1_000));

    let engine =
        FallbackAsrEngine::new(vec![e1.as_dyn(), e2.as_dyn()], clock, config(3, 60_000)).unwrap();

    let mut session = engine.start(opts()).unwrap();
    assert_eq!(e1.start_calls(), 1);
    assert_eq!(e2.start_calls(), 1);

    session.cancel().unwrap();
    assert_eq!(e1.cancel_calls(), 0);
    assert_eq!(e2.cancel_calls(), 1);
}

#[test]
fn interrupt_forwards_only_to_currently_active_engine_and_stops_fallback() {
    let e1 = ScriptedEngine::new(
        "e1",
        false,
        SessionPlan::FailFinish(AppError::network("down")),
    );
    let gate = Arc::new(Gate::new());
    let e2 = ScriptedEngine::with_gate(
        "e2",
        false,
        SessionPlan::BlockUntilInterrupt {
            after: AppError::network("closed on interrupt"),
        },
        Arc::clone(&gate),
    );
    let e3 = ScriptedEngine::new("e3", true, succeed("must not run"));
    let clock = Arc::new(FakeClock::new(1_000));

    let engine = FallbackAsrEngine::new(
        vec![e1.as_dyn(), e2.as_dyn(), e3.as_dyn()],
        clock,
        config(1, 60_000),
    )
    .unwrap();

    let worker_engine = engine.clone();
    let handle = thread::spawn(move || worker_engine.transcribe(&[0.1, 0.2], opts()));

    gate.wait_until_entered();
    engine.interrupt();

    let err = handle.join().unwrap().unwrap_err();
    assert_eq!(err.kind, ErrorKind::Cancelled);
    assert_eq!(
        e1.interrupt_calls(),
        0,
        "earlier failed engine must not be interrupted"
    );
    assert_eq!(
        e2.interrupt_calls(),
        1,
        "active engine must receive interrupt"
    );
    assert_eq!(
        e3.interrupt_calls(),
        0,
        "unreached engine must not be interrupted"
    );
    assert_eq!(
        e3.transcribe_calls(),
        0,
        "interrupted call must not fall back to e3"
    );

    e2.queue(succeed("after interrupt"));
    let transcript = engine.transcribe(&[0.3], opts()).unwrap();
    assert_eq!(transcript.raw_text, "after interrupt");
    assert_eq!(
        e1.transcribe_calls(),
        1,
        "e1 was skipped after 1 real failure"
    );
    assert_eq!(
        e2.transcribe_calls(),
        2,
        "e2 was not skipped due to interrupt"
    );
}

#[test]
fn interrupt_during_streaming_session_finish_targets_only_active_engine() {
    let e1 = ScriptedEngine::new(
        "e1",
        false,
        SessionPlan::FailStart(AppError::network("connect")),
    );
    let gate = Arc::new(Gate::new());
    let e2 = ScriptedEngine::with_gate(
        "e2",
        false,
        SessionPlan::BlockUntilInterrupt {
            after: AppError::cancelled("stopped"),
        },
        Arc::clone(&gate),
    );
    let e3 = ScriptedEngine::new("e3", true, succeed("must not run"));
    let clock = Arc::new(FakeClock::new(1_000));

    let engine = FallbackAsrEngine::new(
        vec![e1.as_dyn(), e2.as_dyn(), e3.as_dyn()],
        clock,
        config(3, 60_000),
    )
    .unwrap();

    let mut session = engine.start(opts()).unwrap();
    session.push_audio(&[0.1, 0.2]).unwrap();

    let handle = thread::spawn(move || session.finish());
    gate.wait_until_entered();
    engine.interrupt();

    let err = handle.join().unwrap().unwrap_err();
    assert_eq!(err.kind, ErrorKind::Cancelled);
    assert_eq!(e1.interrupt_calls(), 0);
    assert_eq!(e2.interrupt_calls(), 1);
    assert_eq!(e3.interrupt_calls(), 0);
    assert_eq!(e3.start_calls(), 0);
}
