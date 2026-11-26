use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};

use dictation_types::{AppError, AppResult, CancelToken};

use crate::worker::{Pipes, lock};

/// Serialises access to one worker's pipes across batch and streaming operations while allowing
/// streaming sessions to split stdin and stdout across threads and return them intact on finish.
pub(crate) struct PipeSlot {
    pipes: Mutex<Option<Pipes>>,
    ready: Condvar,
    usable: Arc<AtomicBool>,
}

impl PipeSlot {
    pub(crate) fn new(pipes: Pipes, usable: Arc<AtomicBool>) -> Self {
        Self {
            pipes: Mutex::new(Some(pipes)),
            ready: Condvar::new(),
            usable,
        }
    }

    /// Waits for exclusive access to the worker pipes; cancelling while waiting returns
    /// immediately without disturbing whichever operation currently owns the worker.
    pub(crate) fn checkout(self: &Arc<Self>, cancel: &CancelToken) -> AppResult<Pipes> {
        let slot = Arc::clone(self);
        let _watch = cancel.on_cancel(move || {
            slot.ready.notify_all();
        });
        let mut guard = lock(&self.pipes);
        loop {
            if cancel.is_cancelled() {
                return Err(AppError::cancelled("the recognition was stopped"));
            }
            if !self.usable.load(Ordering::SeqCst) {
                return Err(
                    AppError::asr("the recognition worker is not running").with_retryable(true)
                );
            }
            if let Some(pipes) = guard.take() {
                return Ok(pipes);
            }
            guard = self
                .ready
                .wait(guard)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    pub(crate) fn checkin(&self, pipes: Pipes) {
        *lock(&self.pipes) = Some(pipes);
        self.ready.notify_all();
    }

    pub(crate) fn mark_unusable(&self) {
        self.usable.store(false, Ordering::SeqCst);
        self.ready.notify_all();
    }
}
