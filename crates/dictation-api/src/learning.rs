use dictation_types::{
    AppResult, CandidateId, LearningCandidate, LearningObservation, LearningStatus,
};

/// Local store for vocabulary learning observations and pending review candidates.
pub trait LearningStore: Send + Sync {
    /// Folds an observation for `(misheard, canonical)` into stored tracking, promoting the pair
    /// to [`LearningStatus::Pending`] once thresholds are met. Rejected and already-accepted
    /// pairs are returned unchanged and never re-proposed.
    fn record_observation(&self, observation: LearningObservation) -> AppResult<LearningCandidate>;

    fn get(&self, id: &CandidateId) -> AppResult<Option<LearningCandidate>>;

    /// Records with `status`, or every stored record when `status` is `None`, newest first by
    /// `last_seen_ms`.
    fn list(&self, status: Option<LearningStatus>) -> AppResult<Vec<LearningCandidate>>;

    /// Total stored records across all statuses.
    fn count_all(&self) -> AppResult<usize>;

    fn set_status(&self, id: &CandidateId, status: LearningStatus) -> AppResult<bool>;

    /// Marks observing and pending candidates whose `last_seen_ms` is before
    /// `cutoff_timestamp_ms` as [`LearningStatus::Expired`]. Returns how many expired.
    fn expire_pending(&self, cutoff_timestamp_ms: u64) -> AppResult<usize>;

    /// Removes accepted records whose canonical spelling matches `canonical` case-insensitively,
    /// leaving rejected records intact.
    fn remove_accepted_for_canonical(&self, canonical: &str) -> AppResult<usize>;

    /// Removes every accepted record, leaving rejected records intact.
    fn remove_all_accepted(&self) -> AppResult<usize>;

    /// Removes every learning record across all statuses, including rejected pairs.
    fn clear(&self) -> AppResult<()>;
}
