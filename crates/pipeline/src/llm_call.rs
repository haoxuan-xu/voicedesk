use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use dictation_api::LlmEngine;
use dictation_types::{AppError, AppResult, CancelToken, LlmCompletion, LlmRequest};

pub(crate) enum CallOutcome {
    Completed(LlmCompletion),
    TimedOut,
    Cancelled,
    Failed(AppError),
}

struct WaitState {
    slot: Mutex<WaitSlot>,
    wake: Condvar,
}

struct WaitSlot {
    result: Option<AppResult<LlmCompletion>>,
    cancelled: bool,
    last_activity: Instant,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) type DeltaCallback = Box<dyn FnMut(&str) + Send>;

/// Runs `request` against `llm` with a wall-clock `timeout` and cooperative `cancel`,
/// interrupting the engine and dropping the stream immediately when either fires.
pub(crate) fn run(
    llm: Arc<dyn LlmEngine>,
    request: LlmRequest,
    timeout: Duration,
    cancel: &CancelToken,
    thread_name: &str,
) -> CallOutcome {
    run_with_deadlines(llm, request, timeout, timeout, cancel, thread_name, None)
}

/// Runs `request` against `llm`, forwarding each non-empty streamed chunk to `on_delta` while
/// enforcing both an inter-chunk `idle_timeout` and a hard wall-clock `max_duration` cap.
pub(crate) fn run_streaming(
    llm: Arc<dyn LlmEngine>,
    request: LlmRequest,
    idle_timeout: Duration,
    max_duration: Duration,
    cancel: &CancelToken,
    thread_name: &str,
    on_delta: DeltaCallback,
) -> CallOutcome {
    run_with_deadlines(
        llm,
        request,
        idle_timeout,
        max_duration,
        cancel,
        thread_name,
        Some(on_delta),
    )
}

fn run_with_deadlines(
    llm: Arc<dyn LlmEngine>,
    request: LlmRequest,
    idle_timeout: Duration,
    max_duration: Duration,
    cancel: &CancelToken,
    thread_name: &str,
    on_delta: Option<DeltaCallback>,
) -> CallOutcome {
    if cancel.is_cancelled() {
        return CallOutcome::Cancelled;
    }

    let started = Instant::now();
    let hard_deadline = started + max_duration;
    let state = Arc::new(WaitState {
        slot: Mutex::new(WaitSlot {
            result: None,
            cancelled: false,
            last_activity: started,
        }),
        wake: Condvar::new(),
    });
    let stop = Arc::new(AtomicBool::new(false));

    let wake_state = Arc::clone(&state);
    let wake_stop = Arc::clone(&stop);
    let cancel_llm = Arc::clone(&llm);
    let _watch = cancel.on_cancel(move || {
        wake_stop.store(true, Ordering::SeqCst);
        cancel_llm.interrupt();
        let mut slot = lock(&wake_state.slot);
        slot.cancelled = true;
        wake_state.wake.notify_all();
    });

    let worker_state = Arc::clone(&state);
    let worker_stop = Arc::clone(&stop);
    let worker_cancel = cancel.clone();
    let worker_llm = Arc::clone(&llm);
    let spawned = thread::Builder::new()
        .name(thread_name.to_owned())
        .spawn(move || {
            let result = collect_stream(
                &*worker_llm,
                request,
                hard_deadline,
                &worker_state,
                &worker_stop,
                &worker_cancel,
                on_delta,
            );
            if let Some(result) = result {
                let mut slot = lock(&worker_state.slot);
                slot.result = Some(result);
                worker_state.wake.notify_all();
            }
        });
    if let Err(error) = spawned {
        return CallOutcome::Failed(AppError::internal(format!(
            "could not start {thread_name} thread: {error}"
        )));
    }

    let mut slot = lock(&state.slot);
    loop {
        if slot.cancelled || cancel.is_cancelled() {
            stop.store(true, Ordering::SeqCst);
            return CallOutcome::Cancelled;
        }
        if let Some(result) = slot.result.take() {
            return match result {
                Ok(completion) => CallOutcome::Completed(completion),
                Err(error) => CallOutcome::Failed(error),
            };
        }
        let effective_deadline = (slot.last_activity + idle_timeout).min(hard_deadline);
        let Some(remaining) = effective_deadline.checked_duration_since(Instant::now()) else {
            stop.store(true, Ordering::SeqCst);
            llm.interrupt();
            return CallOutcome::TimedOut;
        };
        let (next, _) = state
            .wake
            .wait_timeout(slot, remaining)
            .unwrap_or_else(PoisonError::into_inner);
        slot = next;
    }
}

/// Consumes chunks until completion, error, cancellation or deadline; returns `None` when
/// stopped early so the stream is dropped immediately.
fn collect_stream(
    llm: &dyn LlmEngine,
    request: LlmRequest,
    hard_deadline: Instant,
    state: &WaitState,
    stop: &AtomicBool,
    cancel: &CancelToken,
    mut on_delta: Option<DeltaCallback>,
) -> Option<AppResult<LlmCompletion>> {
    let stopped =
        || stop.load(Ordering::SeqCst) || cancel.is_cancelled() || Instant::now() >= hard_deadline;
    if stopped() {
        return None;
    }
    let stream = match llm.complete(request) {
        Ok(stream) => stream,
        Err(error) => return Some(Err(error)),
    };
    let mut completion = LlmCompletion {
        text: String::new(),
        usage: None,
        truncated: false,
    };
    for item in stream {
        if stopped() {
            return None;
        }
        match item {
            Ok(chunk) => {
                {
                    let mut slot = lock(&state.slot);
                    slot.last_activity = Instant::now();
                    state.wake.notify_all();
                }
                if !chunk.delta.is_empty() {
                    if let Some(callback) = on_delta.as_mut() {
                        callback(&chunk.delta);
                    }
                    completion.text.push_str(&chunk.delta);
                }
                if chunk.usage.is_some() {
                    completion.usage = chunk.usage;
                }
                completion.truncated |= chunk.truncated;
            }
            Err(error) => return Some(Err(error)),
        }
    }
    if stopped() {
        return None;
    }
    Some(Ok(completion))
}
