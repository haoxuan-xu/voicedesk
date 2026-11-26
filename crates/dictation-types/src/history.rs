use crate::{HistoryId, ModeId, Transcript};

/// A fallback speech recognition candidate that was skipped during a dictation and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedFallback {
    pub engine: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HistoryEntry {
    pub id: HistoryId,
    pub transcript: Transcript,
    pub mode_id: ModeId,
    pub created_at_ms: u64,
    pub audio_path: Option<String>,
    /// The number of characters of the text that was used.
    pub character_count: usize,
    /// False when insertion and clipboard fallback both failed (or the text was never placed).
    pub inserted: bool,
    /// Speech recognition engine that produced this entry, when known.
    pub engine: Option<String>,
    /// Speech recognition model that produced this entry, when known.
    pub model: Option<String>,
    /// Whether a fallback speech recognition engine handled this entry, when known.
    pub used_fallback: Option<bool>,
    /// Stable failure category of the primary engine when a fallback ran.
    pub primary_failure_kind: Option<String>,
    /// Fallback engines skipped before a winner handled the dictation, with reasons.
    pub skipped_fallbacks: Vec<SkippedFallback>,
    /// Actual delivery method used for this entry (or fallback/display-only/failed).
    pub insert_method: Option<String>,
}

impl HistoryEntry {
    pub fn new(id: HistoryId, transcript: Transcript, mode_id: ModeId, created_at_ms: u64) -> Self {
        let character_count = transcript.effective_text().chars().count();
        Self {
            id,
            transcript,
            mode_id,
            created_at_ms,
            audio_path: None,
            character_count,
            inserted: true,
            engine: None,
            model: None,
            used_fallback: None,
            primary_failure_kind: None,
            skipped_fallbacks: Vec::new(),
            insert_method: None,
        }
    }

    pub fn with_audio_path(mut self, audio_path: impl Into<String>) -> Self {
        self.audio_path = Some(audio_path.into());
        self
    }

    pub fn with_inserted(mut self, inserted: bool) -> Self {
        self.inserted = inserted;
        self
    }

    pub fn with_engine(mut self, engine: impl Into<String>) -> Self {
        self.engine = Some(engine.into());
        self
    }

    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.model = Some(model.into());
        self
    }

    pub fn with_used_fallback(mut self, used_fallback: bool) -> Self {
        self.used_fallback = Some(used_fallback);
        self
    }

    pub fn with_primary_failure_kind(mut self, primary_failure_kind: impl Into<String>) -> Self {
        self.primary_failure_kind = Some(primary_failure_kind.into());
        self
    }

    pub fn with_skipped_fallbacks(mut self, skipped_fallbacks: Vec<SkippedFallback>) -> Self {
        self.skipped_fallbacks = skipped_fallbacks;
        self
    }

    pub fn with_insert_method(mut self, insert_method: impl Into<String>) -> Self {
        self.insert_method = Some(insert_method.into());
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct HistoryQuery {
    pub search_text: Option<String>,
    pub mode_id: Option<ModeId>,
    pub limit: Option<usize>,
    pub offset: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HistoryStats {
    pub total_entries: usize,
    pub total_audio_duration_ms: u64,
    pub total_characters: usize,
}
