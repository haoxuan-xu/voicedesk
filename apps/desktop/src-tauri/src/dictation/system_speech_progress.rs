//! Leading-plus-trailing progress throttling for system speech asset installation.

use std::sync::{Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

use dictation_types::AppResult;
use engine_worker::SystemSpeechAssetProgress;

#[derive(Default)]
struct ThrottleSlot {
    latest: Option<SystemSpeechAssetProgress>,
    closed: bool,
    flush_on_close: bool,
}

#[derive(Default)]
struct ThrottleShared {
    slot: Mutex<ThrottleSlot>,
    wake: Condvar,
}

struct CloseOnDrop<'a>(&'a ThrottleShared);

impl Drop for CloseOnDrop<'_> {
    fn drop(&mut self) {
        let mut guard = self.0.slot.lock().unwrap_or_else(PoisonError::into_inner);
        if !guard.closed {
            guard.closed = true;
            guard.latest = None;
            self.0.wake.notify_all();
        }
    }
}

fn is_finished_progress(progress: &SystemSpeechAssetProgress) -> bool {
    !progress.indeterminate
        && progress.total_units > 0
        && progress.completed_units >= progress.total_units
}

/// Runs `work` while forwarding progress updates to `emit` with leading delivery and a trailing
/// flush so rapid updates stay throttled without dropping the last update when the helper goes
/// quiet. Mode transitions (`indeterminate` flipping) and completion bypass the throttle window.
pub(super) fn run_with_progress_throttle<T, F, E>(every: Duration, emit: E, work: F) -> AppResult<T>
where
    F: FnOnce(&dyn Fn(&SystemSpeechAssetProgress)) -> AppResult<T>,
    E: Fn(&SystemSpeechAssetProgress) + Sync,
{
    let shared = ThrottleShared::default();
    std::thread::scope(|scope| {
        let shared_ref = &shared;
        let emit_ref = &emit;
        scope.spawn(move || {
            let mut last_sent: Option<(Instant, bool)> = None;
            let mut guard = shared_ref
                .slot
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            loop {
                if let Some(progress) = guard.latest.as_ref() {
                    let urgent = is_finished_progress(progress)
                        || every.is_zero()
                        || last_sent.is_none_or(|(_, was)| was != progress.indeterminate)
                        || (guard.closed && guard.flush_on_close);
                    let wait = if urgent {
                        Duration::ZERO
                    } else {
                        let elapsed = last_sent
                            .map(|(at, _)| at.elapsed())
                            .unwrap_or(Duration::MAX);
                        every.saturating_sub(elapsed)
                    };
                    if wait.is_zero() {
                        let next = guard.latest.take().expect("progress checked above");
                        drop(guard);
                        emit_ref(&next);
                        last_sent = Some((Instant::now(), next.indeterminate));
                        guard = shared_ref
                            .slot
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner);
                        continue;
                    }
                    let (next_guard, _) = shared_ref
                        .wake
                        .wait_timeout(guard, wait)
                        .unwrap_or_else(PoisonError::into_inner);
                    guard = next_guard;
                } else if guard.closed {
                    break;
                } else {
                    guard = shared_ref
                        .wake
                        .wait(guard)
                        .unwrap_or_else(PoisonError::into_inner);
                }
            }
        });

        let _close_guard = CloseOnDrop(&shared);
        let on_progress = |progress: &SystemSpeechAssetProgress| {
            let mut guard = shared.slot.lock().unwrap_or_else(PoisonError::into_inner);
            if !guard.closed {
                guard.latest = Some(progress.clone());
                shared.wake.notify_one();
            }
        };

        let result = work(&on_progress);

        {
            let mut guard = shared.slot.lock().unwrap_or_else(PoisonError::into_inner);
            guard.closed = true;
            if result.is_ok() {
                guard.flush_on_close = true;
            } else {
                guard.latest = None;
            }
            shared.wake.notify_all();
        }
        result
    })
}
