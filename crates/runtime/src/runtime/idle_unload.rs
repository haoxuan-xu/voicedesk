use pipeline::DictationState;

use super::{MS_PER_SECOND, RuntimeEvent, Worker};

impl Worker {
    pub(super) fn immediate_unload_enabled(&self) -> bool {
        self.setup
            .as_ref()
            .is_some_and(|setup| setup.settings.model_idle_unload_secs == Some(0))
    }

    /// Unloads any local models once they have gone unused for as long as the user lets them stay.
    pub(super) fn unload_if_idle(&self) {
        let (Some(setup), Some(current)) = (&self.setup, &self.current) else {
            return;
        };
        let Some(secs) = setup.settings.model_idle_unload_secs else {
            return;
        };
        if current.pipeline.state() != DictationState::Idle {
            return;
        }
        let timeout_ms = secs.saturating_mul(MS_PER_SECOND);
        for slot in &current.local_engines {
            if let Err(error) = slot.engine.unload_idle(timeout_ms) {
                log::error!(
                    target: "runtime",
                    "Failed to unload idle speech model '{}' (kind={}): {error}",
                    slot.model,
                    error.kind.code()
                );
                self.emit(RuntimeEvent::Failed(error));
            }
        }
    }

    /// Immediately unloads all loaded local speech models when `model_idle_unload_secs == Some(0)`
    /// and no dictation is active. Any in-flight background preload is caught via
    /// `Command::PreloadFinished` once it returns.
    pub(super) fn unload_if_immediate(&self) {
        if !self.immediate_unload_enabled() {
            return;
        }
        let Some(current) = &self.current else {
            return;
        };
        if current.pipeline.state() != DictationState::Idle {
            return;
        }
        for slot in &current.local_engines {
            if let Err(error) = slot.engine.unload_idle(0) {
                log::error!(
                    target: "runtime",
                    "Failed to immediately unload speech model '{}' (kind={}): {error}",
                    slot.model,
                    error.kind.code()
                );
                self.emit(RuntimeEvent::Failed(error));
            }
        }
    }
}
