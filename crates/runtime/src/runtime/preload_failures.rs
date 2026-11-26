use std::collections::BTreeMap;

use dictation_types::{AppError, ModelId};

/// Tracks the latest background preload failure per model across generations so stale threads
/// from previously selected models cannot overwrite newer load results.
#[derive(Default)]
pub(super) struct PreloadFailures {
    next_generation: u64,
    active: BTreeMap<ModelId, u64>,
    errors: BTreeMap<ModelId, AppError>,
}

impl PreloadFailures {
    pub(super) fn begin(&mut self, model: &ModelId) -> u64 {
        self.next_generation = self.next_generation.saturating_add(1);
        let generation = self.next_generation;
        self.active.insert(model.clone(), generation);
        self.errors.remove(model);
        generation
    }

    pub(super) fn record_success(&mut self, model: &ModelId, generation: u64) {
        if self.active.get(model) == Some(&generation) {
            self.errors.remove(model);
        }
    }

    pub(super) fn record_failure(&mut self, model: &ModelId, generation: u64, error: AppError) {
        if self.active.get(model) == Some(&generation) && !error.is_cancelled() {
            self.errors.insert(model.clone(), error);
        }
    }

    pub(super) fn clear_model(&mut self, model: &ModelId) {
        self.active.remove(model);
        self.errors.remove(model);
    }

    pub(super) fn clear_all(&mut self) {
        self.active.clear();
        self.errors.clear();
    }

    pub(super) fn get(&self, model: &ModelId) -> Option<AppError> {
        self.errors.get(model).cloned()
    }

    pub(super) fn contains(&self, model: &ModelId) -> bool {
        self.errors.contains_key(model)
    }
}
