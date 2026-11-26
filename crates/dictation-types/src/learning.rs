use crate::{AppError, AppResult, CandidateId, HistoryId, Language};

/// Where a vocabulary learning observation came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LearningSource {
    /// Diff between cleaned text and language-model correction output.
    LlmCorrection,
    /// Manual edit made by the user in dictation history.
    HistoryEdit,
}

named_values!(LearningSource, "learning source", {
    LlmCorrection => "llm-correction",
    HistoryEdit => "history-edit",
});

/// Lifecycle state of a tracked `misheard -> canonical` candidate pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LearningStatus {
    /// Seen before, not yet meeting the review thresholds.
    Observing,
    /// Met the review thresholds and waiting for the user to accept or reject.
    Pending,
    /// Accepted by the user into the personal dictionary.
    Accepted,
    /// Rejected by the user; future observations of the same pair are ignored.
    Rejected,
    /// Timed out while waiting for review; future observations start a fresh cycle.
    Expired,
}

named_values!(LearningStatus, "learning status", {
    Observing => "observing",
    Pending => "pending",
    Accepted => "accepted",
    Rejected => "rejected",
    Expired => "expired",
});

/// A tracked `misheard -> canonical` learning observation record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LearningCandidate {
    pub id: CandidateId,
    pub misheard: String,
    pub canonical: String,
    pub language: Option<Language>,
    pub source: LearningSource,
    pub count: u32,
    pub distinct_days: u32,
    pub first_seen_ms: u64,
    pub last_seen_ms: u64,
    pub history_id: Option<HistoryId>,
    pub status: LearningStatus,
}

/// One new observation to fold into [`LearningCandidate`] tracking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LearningObservation {
    pub misheard: String,
    pub canonical: String,
    pub language: Option<Language>,
    pub source: LearningSource,
    pub weight: u32,
    pub min_occurrences: u32,
    pub min_distinct_days: u32,
    pub observed_at_ms: u64,
    pub history_id: Option<HistoryId>,
}

impl LearningObservation {
    pub fn validate(&self) -> AppResult<()> {
        if self.misheard.trim().is_empty() {
            return Err(AppError::validation("misheard text must not be empty"));
        }
        if self.canonical.trim().is_empty() {
            return Err(AppError::validation("canonical text must not be empty"));
        }
        if self.misheard.trim() == self.canonical.trim() {
            return Err(AppError::validation(
                "misheard and canonical text must differ",
            ));
        }
        if self.weight == 0 {
            return Err(AppError::validation(
                "observation weight must be greater than zero",
            ));
        }
        if self.min_occurrences == 0 {
            return Err(AppError::validation(
                "min_occurrences must be greater than zero",
            ));
        }
        if self.min_distinct_days == 0 {
            return Err(AppError::validation(
                "min_distinct_days must be greater than zero",
            ));
        }
        Ok(())
    }
}
