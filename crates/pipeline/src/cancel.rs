use std::sync::{Arc, Mutex, PoisonError};

use dictation_api::AsrEngine;
use dictation_types::CancelToken;

/// Cancels the dictation being processed from another thread; what is left of it is dropped
/// and nothing is inserted.
#[derive(Clone)]
pub struct CancelHandle {
    /// Replaced on each new dictation so cancellations for an earlier dictation stay isolated
    /// from the next one.
    token: Arc<Mutex<CancelToken>>,
    engine: Arc<dyn AsrEngine>,
}

impl CancelHandle {
    pub(crate) fn new(engine: Arc<dyn AsrEngine>) -> Self {
        Self {
            token: Arc::new(Mutex::new(CancelToken::new())),
            engine,
        }
    }

    pub fn cancel(&self) {
        let token = self.token();
        token.cancel();
        self.engine.interrupt();
    }

    pub(crate) fn is_cancelled(&self) -> bool {
        self.token().is_cancelled()
    }

    /// Snapshot of the current dictation's token for registering cancellation callbacks.
    pub(crate) fn token(&self) -> CancelToken {
        self.token
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub(crate) fn reset(&self) {
        *self.token.lock().unwrap_or_else(PoisonError::into_inner) = CancelToken::new();
    }
}
