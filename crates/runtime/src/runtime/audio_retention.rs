use super::{MS_PER_SECOND, RuntimeEvent, SECONDS_PER_DAY, Worker};

/// Cutoff timestamp (ms since Unix epoch) before which kept history entries expire:
/// - `None` (keep forever) or `Some(0)` yields `None` (nothing expires);
/// - `Some(days)` expires entries older than `days` days.
pub fn history_retention_cutoff_ms(now_ms: u64, retention_days: Option<u32>) -> Option<u64> {
    let days = retention_days?;
    if days == 0 {
        None
    } else {
        let kept_ms = u64::from(days) * SECONDS_PER_DAY * MS_PER_SECOND;
        Some(now_ms.saturating_sub(kept_ms))
    }
}

/// Cutoff timestamp (ms since Unix epoch) before which kept recordings expire:
/// - `None` (keep forever) yields `None` (nothing expires);
/// - `Some(0)` (do not save) expires everything up through `now_ms`;
/// - `Some(days)` expires recordings older than `days` days.
pub fn audio_retention_cutoff_ms(now_ms: u64, retention_days: Option<u32>) -> Option<u64> {
    let days = retention_days?;
    if days == 0 {
        Some(now_ms.saturating_add(1))
    } else {
        let kept_ms = u64::from(days) * SECONDS_PER_DAY * MS_PER_SECOND;
        Some(now_ms.saturating_sub(kept_ms))
    }
}

impl Worker {
    /// Prunes expired history entries and expired recordings according to the active retention
    /// policy. When `force` is `false`, periodic sweeps wait until `retention_prune_interval_ms`
    /// has elapsed since the previous sweep. When saving history is turned off, existing history
    /// entries and recordings are left untouched.
    pub(super) fn prune_retention(&mut self, force: bool) {
        let Some(setup) = &self.setup else {
            return;
        };
        if !setup.settings.history_enabled {
            return;
        }
        let now_ms = self.clock.now_ms();
        if !force
            && let Some(last_ms) = self.last_retention_prune_ms
            && now_ms.saturating_sub(last_ms) < self.deps.config.retention_prune_interval_ms
        {
            return;
        }
        self.last_retention_prune_ms = Some(now_ms);

        let Some(history) = &self.deps.history else {
            return;
        };
        if let Some(cutoff) =
            history_retention_cutoff_ms(now_ms, setup.settings.history_retention_days)
        {
            match history.prune_expired_entries(cutoff) {
                Ok(pruned) if pruned > 0 => {
                    log::info!(
                        target: "runtime",
                        "Pruned {pruned} expired history entry(ies) older than {cutoff}"
                    );
                }
                Ok(_) => {}
                Err(error) => {
                    log::error!(
                        target: "runtime",
                        "Could not prune expired history entries (kind={}): {error}",
                        error.kind.code()
                    );
                    self.emit(RuntimeEvent::Failed(error));
                }
            }
        }
        if let Some(cutoff) = audio_retention_cutoff_ms(now_ms, setup.settings.audio_retention_days)
        {
            match history.prune_expired_audio(cutoff) {
                Ok(pruned) if pruned > 0 => {
                    log::info!(
                        target: "runtime",
                        "Pruned {pruned} expired audio recording(s) older than {cutoff}"
                    );
                }
                Ok(_) => {}
                Err(error) => {
                    log::error!(
                        target: "runtime",
                        "Could not prune expired audio recordings (kind={}): {error}",
                        error.kind.code()
                    );
                    self.emit(RuntimeEvent::Failed(error));
                }
            }
        }
    }

    /// Expires observing and pending vocabulary learning candidates past the configured window.
    pub(super) fn expire_learning_candidates(&self) {
        if let Some(learning) = &self.deps.learning
            && let Err(error) = crate::learning::expire_pending(
                &**learning,
                &self.deps.config.learning,
                self.clock.now_ms(),
            )
        {
            self.emit(RuntimeEvent::Failed(error));
        }
    }
}
