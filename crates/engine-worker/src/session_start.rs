use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use asr_local::{RecognitionTimeoutTuning, StreamingSpeechSession};
use dictation_types::{AppError, AppResult, AsrOptions, CancelToken};

use crate::pipe_slot::PipeSlot;
use crate::session::{ReaderState, open_streaming_session};
use crate::wire::{Reply, Request, StartSessionRequest};
use crate::worker::{Pipes, WorkerProcess, lock, stop};

#[derive(Default)]
struct HandshakeWatch {
    done: bool,
    cancelled: bool,
    cancel_deadline: Option<Instant>,
    timed_out: bool,
    killed: bool,
}

/// Sends `CancelSession` and waits up to `grace` for `SessionCancelled`, killing the worker if
/// it does not answer in time. Returns `true` only when the worker replied cleanly and remains
/// reusable.
fn cancel_started_session(
    pipes: &mut Pipes,
    slot: &PipeSlot,
    process: &WorkerProcess,
    killed_for_cancel: &AtomicBool,
    grace: Duration,
) -> bool {
    if grace.is_zero() {
        killed_for_cancel.store(true, Ordering::SeqCst);
        slot.mark_unusable();
        process.kill();
        return false;
    }
    let state = (Mutex::new((false, false)), Condvar::new());
    let cleaned = thread::scope(|scope| {
        let state_ref = &state;
        scope.spawn(move || {
            let (lock_state, arrived) = state_ref;
            let (mut guard, waited) = arrived
                .wait_timeout_while(lock(lock_state), grace, |(done, _)| !*done)
                .unwrap_or_else(PoisonError::into_inner);
            if !guard.0 && waited.timed_out() {
                guard.1 = true;
                killed_for_cancel.store(true, Ordering::SeqCst);
                slot.mark_unusable();
                process.kill();
            }
        });

        let outcome = pipes
            .send(&Request::CancelSession, &[])
            .and_then(|()| pipes.reply());
        {
            let mut guard = lock(&state.0);
            guard.0 = true;
            state.1.notify_all();
        }
        outcome
    });
    let killed = lock(&state.0).1;
    !killed && matches!(cleaned, Ok(Some(Reply::SessionCancelled)))
}

fn fail_start(
    slot: &PipeSlot,
    process: &WorkerProcess,
    detail: impl std::fmt::Display,
) -> AppError {
    slot.mark_unusable();
    let ended = stop(process);
    AppError::asr(format!(
        "the recognition engine stopped in the middle of a recognition ({detail}; {ended})"
    ))
    .with_retryable(true)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn start_session(
    slot: Arc<PipeSlot>,
    process: Arc<WorkerProcess>,
    usable: Arc<AtomicBool>,
    killed_for_cancel: Arc<AtomicBool>,
    recognition_timeout: RecognitionTimeoutTuning,
    sample_rate_hz: u32,
    opts: &AsrOptions,
    partial_min_interval_ms: u64,
    cancel: &CancelToken,
) -> AppResult<Box<dyn StreamingSpeechSession>> {
    let mut pipes = slot.checkout(cancel)?;
    if cancel.is_cancelled() {
        slot.checkin(pipes);
        return Err(AppError::cancelled("the recognition was stopped"));
    }

    let start_limit = recognition_timeout.limit_for_samples(0, sample_rate_hz);
    let cancel_grace = recognition_timeout.cancel_grace();
    let request = Request::StartSession(StartSessionRequest::new(
        sample_rate_hz,
        opts,
        partial_min_interval_ms,
    ));

    let shared = Arc::new((Mutex::new(HandshakeWatch::default()), Condvar::new()));
    let watch = {
        let shared = Arc::clone(&shared);
        cancel.on_cancel(move || {
            let mut state = lock(&shared.0);
            if !state.done && !state.cancelled {
                state.cancelled = true;
                shared.1.notify_all();
            }
        })
    };

    let reply = thread::scope(|scope| {
        let shared_ref = &shared;
        let slot_ref = &slot;
        let process_ref = &process;
        let killed_for_cancel_ref = &killed_for_cancel;
        scope.spawn(move || {
            let start_deadline = Instant::now() + start_limit;
            let mut state = lock(&shared_ref.0);
            while !state.done {
                let now = Instant::now();
                let limit = if state.cancelled {
                    *state
                        .cancel_deadline
                        .get_or_insert_with(|| (now + cancel_grace).min(start_deadline))
                } else {
                    start_deadline
                };
                if now >= limit {
                    if state.cancelled {
                        killed_for_cancel_ref.store(true, Ordering::SeqCst);
                    } else {
                        state.timed_out = true;
                    }
                    state.killed = true;
                    slot_ref.mark_unusable();
                    process_ref.kill();
                    break;
                }
                let (guard, _) = shared_ref
                    .1
                    .wait_timeout(state, limit.saturating_duration_since(now))
                    .unwrap_or_else(PoisonError::into_inner);
                state = guard;
            }
        });

        let reply = if usable.load(Ordering::SeqCst) {
            pipes.send(&request, &[]).and_then(|()| pipes.reply())
        } else {
            Ok(None)
        };
        {
            let mut state = lock(&shared.0);
            state.done = true;
            shared.1.notify_all();
        }
        reply
    });
    drop(watch);

    let (timed_out, cancelled, killed, cancel_deadline) = {
        let state = lock(&shared.0);
        (
            state.timed_out,
            state.cancelled,
            state.killed,
            state.cancel_deadline,
        )
    };
    if timed_out {
        slot.mark_unusable();
        stop(&process);
        return Err(AppError::timeout(format!(
            "starting the streaming session did not finish within {} ms",
            start_limit.as_millis()
        )));
    }
    if cancelled || cancel.is_cancelled() {
        if !killed && usable.load(Ordering::SeqCst) {
            match reply {
                Ok(Some(Reply::Failed(_))) => slot.checkin(pipes),
                Ok(Some(Reply::SessionStarted)) => {
                    let remaining = cancel_deadline.map_or(cancel_grace, |deadline| {
                        deadline.saturating_duration_since(Instant::now())
                    });
                    if cancel_started_session(
                        &mut pipes,
                        &slot,
                        &process,
                        &killed_for_cancel,
                        remaining,
                    ) && usable.load(Ordering::SeqCst)
                    {
                        slot.checkin(pipes);
                    } else {
                        killed_for_cancel.store(true, Ordering::SeqCst);
                        slot.mark_unusable();
                        stop(&process);
                    }
                }
                _ => {
                    killed_for_cancel.store(true, Ordering::SeqCst);
                    slot.mark_unusable();
                    stop(&process);
                }
            }
        } else {
            killed_for_cancel.store(true, Ordering::SeqCst);
            slot.mark_unusable();
            stop(&process);
        }
        return Err(AppError::cancelled("the recognition was stopped"));
    }
    if !usable.load(Ordering::SeqCst) {
        return Err(fail_start(
            &slot,
            &process,
            "the worker is no longer running",
        ));
    }

    match reply {
        Ok(Some(Reply::SessionStarted)) => {}
        Ok(Some(Reply::Failed(err))) => {
            slot.checkin(pipes);
            return Err(err.into());
        }
        Ok(Some(other)) => {
            return Err(fail_start(
                &slot,
                &process,
                format_args!("unexpected start reply {other:?}"),
            ));
        }
        Ok(None) => return Err(fail_start(&slot, &process, "the worker ended")),
        Err(err) => return Err(fail_start(&slot, &process, err)),
    }

    let state = Arc::new((Mutex::new(ReaderState::default()), Condvar::new()));
    open_streaming_session(
        slot,
        process,
        usable,
        killed_for_cancel,
        recognition_timeout,
        sample_rate_hz,
        pipes,
        state,
        cancel,
    )
}
