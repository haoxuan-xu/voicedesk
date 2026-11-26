use configuration::PackageConfig;
use dictation_types::{AppError, AppResult};
use serde::Deserialize;

pub const BUNDLED_CONFIG: &str = include_str!("../runtime.conf.json");

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AsrFallbackConfig {
    /// Consecutive retryable failures before an engine is temporarily skipped.
    pub failures_before_skip: u32,
    /// Milliseconds a skipped engine is avoided before trying it again.
    pub skip_duration_ms: u64,
}

impl AsrFallbackConfig {
    pub fn validate(&self) -> AppResult<()> {
        if self.failures_before_skip == 0 {
            return Err(AppError::validation(
                "the runtime configuration is not valid: asrFallback.failuresBeforeSkip must be greater than zero",
            ));
        }
        if self.skip_duration_ms == 0 {
            return Err(AppError::validation(
                "the runtime configuration is not valid: asrFallback.skipDurationMs must be greater than zero",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LearningConfig {
    /// Weighted observation count required before a candidate enters pending review.
    pub min_occurrences: u32,
    /// Distinct UTC days required before an automatic LLM-correction candidate enters pending
    /// review.
    pub min_distinct_days: u32,
    /// Weighted count added by a single manual edit in history.
    pub history_edit_weight: u32,
    /// Distinct UTC days required before a candidate backed by a manual history edit enters
    /// pending review.
    pub history_edit_min_distinct_days: u32,
    /// Minimum extended grapheme clusters for either side of a learned pair.
    pub min_candidate_graphemes: usize,
    /// Maximum extended grapheme clusters for either side of a learned pair.
    pub max_candidate_graphemes: usize,
    /// Maximum substantive edit hunks allowed in one utterance before discarding it as a rewrite.
    pub max_edits_per_utterance: usize,
    /// Minimum normalised grapheme similarity in `[0, 1]` between before and after utterances.
    pub min_similarity: f64,
    /// Days an observing or pending candidate waits without review or fresh observations before
    /// expiring.
    pub pending_expiry_days: u32,
}

impl LearningConfig {
    pub fn validate(&self) -> AppResult<()> {
        if self.min_occurrences == 0 {
            return Err(AppError::validation(
                "the runtime configuration is not valid: learning.minOccurrences must be greater than zero",
            ));
        }
        if self.min_distinct_days == 0 {
            return Err(AppError::validation(
                "the runtime configuration is not valid: learning.minDistinctDays must be greater than zero",
            ));
        }
        if self.history_edit_weight == 0 {
            return Err(AppError::validation(
                "the runtime configuration is not valid: learning.historyEditWeight must be greater than zero",
            ));
        }
        if self.history_edit_min_distinct_days == 0 {
            return Err(AppError::validation(
                "the runtime configuration is not valid: learning.historyEditMinDistinctDays must be greater than zero",
            ));
        }
        if self.min_candidate_graphemes == 0 {
            return Err(AppError::validation(
                "the runtime configuration is not valid: learning.minCandidateGraphemes must be greater than zero",
            ));
        }
        if self.max_candidate_graphemes < self.min_candidate_graphemes {
            return Err(AppError::validation(
                "the runtime configuration is not valid: learning.maxCandidateGraphemes must be at least minCandidateGraphemes",
            ));
        }
        if self.max_edits_per_utterance == 0 {
            return Err(AppError::validation(
                "the runtime configuration is not valid: learning.maxEditsPerUtterance must be greater than zero",
            ));
        }
        if !(self.min_similarity.is_finite() && (0.0..=1.0).contains(&self.min_similarity)) {
            return Err(AppError::validation(
                "the runtime configuration is not valid: learning.minSimilarity must be between 0 and 1",
            ));
        }
        if self.pending_expiry_days == 0 {
            return Err(AppError::validation(
                "the runtime configuration is not valid: learning.pendingExpiryDays must be greater than zero",
            ));
        }
        Ok(())
    }

    pub fn diff_config(&self) -> text::LearningDiffConfig {
        text::LearningDiffConfig {
            min_candidate_graphemes: self.min_candidate_graphemes,
            max_candidate_graphemes: self.max_candidate_graphemes,
            max_edits_per_utterance: self.max_edits_per_utterance,
            min_similarity: self.min_similarity,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ShortcutRecoveryConfig {
    /// Initial backoff delay before restarting shortcut watching after the system stops it, in
    /// milliseconds.
    pub initial_delay_ms: u64,
    /// Maximum backoff delay between consecutive automatic recovery attempts, in milliseconds.
    pub max_delay_ms: u64,
}

impl ShortcutRecoveryConfig {
    pub fn validate(&self) -> AppResult<()> {
        if self.initial_delay_ms == 0 {
            return Err(AppError::validation(
                "the runtime configuration is not valid: shortcutRecovery.initialDelayMs must be greater than zero",
            ));
        }
        if self.max_delay_ms < self.initial_delay_ms {
            return Err(AppError::validation(
                "the runtime configuration is not valid: shortcutRecovery.maxDelayMs must be at least initialDelayMs",
            ));
        }
        Ok(())
    }
}

/// Parameters controlling live recording pause detection and soft-cap segmentation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CuttingConfig {
    /// Minimum length of the handed-over piece (`0..cut`), in milliseconds, before a pause or
    /// soft cut may separate it from the remaining buffer. Ships at 3500 ms: short enough that
    /// natural ~4 s clause pauses cut early for background recognition (keeping stop-to-text
    /// latency under 1 s), yet long enough to keep brief hesitations and 1-2 s phrases whole
    /// instead of inserting spurious sentence-ending punctuation.
    pub cut_after_ms: u32,
    /// Soft maximum buffered length, in milliseconds, before cutting unbroken speech at its
    /// quietest energy dip. Ships at 7500 ms because single-pass local int8 CPU inference stays
    /// below 1 s up to ~7.5 s of audio and crosses 1 s starting around 8 s (~1.1-1.4 s at 10 s),
    /// bounding worst-case latency when a speaker talks continuously without pauses.
    pub soft_cut_max_ms: u32,
    /// Energy window width, in milliseconds, used to pick the quietest soft-cut point. Ships at
    /// 100 ms to match the duration of brief inter-word/inter-phrase breath dips during continuous
    /// speech while staying wide enough to avoid landing on a single-sample zero crossing.
    pub soft_cut_quiet_window_ms: u32,
    /// Trailing guard distance, in milliseconds, kept ahead of the live buffer end during soft
    /// cuts. Ships at 250 ms (roughly one spoken syllable) so soft cuts never slice across the
    /// active final word currently being spoken.
    pub soft_cut_tail_guard_ms: u32,
    /// Consecutive below-threshold silence duration, in milliseconds, required by the live
    /// cutting detector to close a span. Ships at 180 ms because the neural voice activity model
    /// exhibits 160-340 ms of probability hangover after speech ends: 180 ms plus hangover
    /// corresponds to ~340-520 ms of real silence, cutting natural inter-clause pauses reliably
    /// without breaking 50-150 ms inter-word gaps.
    pub cut_min_silence_ms: u32,
    /// Below-speech exit threshold for the live cutting detector (must stay at or below the audio
    /// detector's `speechThreshold`). Ships at 0.45 to preserve hysteresis under 0.50 while
    /// sitting above the 0.36-0.44 plateau where neural hangover and faint breath frames linger
    /// on ambient noise and otherwise reset pause timing.
    pub cut_silence_threshold: f32,
}

impl CuttingConfig {
    pub fn validate(&self) -> AppResult<()> {
        if self.cut_after_ms == 0
            || self.soft_cut_max_ms == 0
            || self.soft_cut_quiet_window_ms == 0
            || self.cut_min_silence_ms == 0
        {
            return Err(AppError::validation(
                "the runtime configuration is not valid: cutting durations must be greater than zero",
            ));
        }
        if self.soft_cut_max_ms < self.cut_after_ms {
            return Err(AppError::validation(
                "the runtime configuration is not valid: softCutMaxMs must be at least cutAfterMs",
            ));
        }
        if self.soft_cut_tail_guard_ms >= self.soft_cut_max_ms - self.cut_after_ms
            && self.soft_cut_max_ms > self.cut_after_ms
        {
            return Err(AppError::validation(
                "the runtime configuration is not valid: softCutTailGuardMs must leave room between cutAfterMs and softCutMaxMs",
            ));
        }
        if !(self.cut_silence_threshold.is_finite()
            && (0.0..=1.0).contains(&self.cut_silence_threshold))
        {
            return Err(AppError::validation(
                "the runtime configuration is not valid: cutSilenceThreshold must be between 0 and 1",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RuntimeConfig {
    /// How much audio the recording hands over at a time; reads wait about this long, so it
    /// bounds how late stopping can be.
    pub capture_chunk_ms: u32,
    /// The longest gap between the two presses of a double tap.
    pub double_tap_within_ms: u64,
    /// How much new audio is heard before looking for a pause to cut at, so speech is
    /// recognised while recording goes on.
    pub pause_check_ms: u32,
    /// Minimum length of each cut piece (`0..cut`) before handing it off for background
    /// recognition; ships at 3500 ms (see [`CuttingConfig::cut_after_ms`] for rationale).
    pub cut_after_ms: u32,
    /// Soft maximum buffered length before cutting unbroken speech at its quietest dip; ships at
    /// 7500 ms (see [`CuttingConfig::soft_cut_max_ms`] for rationale).
    pub soft_cut_max_ms: u32,
    /// Energy window width, in milliseconds, for soft-cut dip search; ships at 100 ms (see
    /// [`CuttingConfig::soft_cut_quiet_window_ms`] for rationale).
    pub soft_cut_quiet_window_ms: u32,
    /// Trailing guard distance, in milliseconds, kept intact during soft cuts; ships at 250 ms
    /// (see [`CuttingConfig::soft_cut_tail_guard_ms`] for rationale).
    pub soft_cut_tail_guard_ms: u32,
    /// Below-threshold silence duration, in milliseconds, for live pause cutting; ships at 180 ms
    /// (see [`CuttingConfig::cut_min_silence_ms`] for rationale).
    pub cut_min_silence_ms: u32,
    /// Exit threshold for live pause cutting; ships at 0.45 (see
    /// [`CuttingConfig::cut_silence_threshold`] for rationale).
    pub cut_silence_threshold: f32,
    /// How often an idle model is checked for whether it has been unused long enough to unload.
    pub idle_check_ms: u64,
    /// Minimum elapsed time, in milliseconds, between periodic history and recording retention
    /// sweeps on the idle worker tick.
    pub retention_prune_interval_ms: u64,
    /// Polling interval, in milliseconds, while waiting for a cancelled background local LLM load
    /// to shut down during [`crate::DictationRuntime::unload_llm`].
    pub llm_unload_poll_ms: u64,
    /// Maximum wait for synchronous global shortcut supervisor commands (pause, resume, sync,
    /// and escape watching) before timing out.
    pub shortcut_command_timeout_ms: u64,
    /// Exponential backoff tuning for restarting global shortcut watching after the system stops
    /// it.
    pub shortcut_recovery: ShortcutRecoveryConfig,
    /// Tuning for switching to the next recognition engine after retryable failures.
    pub asr_fallback: AsrFallbackConfig,
    /// Thresholds controlling local vocabulary learning from corrections and manual edits.
    pub learning: LearningConfig,
}

impl PackageConfig for RuntimeConfig {
    const NAME: &'static str = "runtime";
    const BUNDLED: &'static str = BUNDLED_CONFIG;

    fn from_json(text: &str) -> AppResult<Self> {
        Self::from_json(text)
    }
}

impl RuntimeConfig {
    pub fn bundled() -> AppResult<Self> {
        Self::from_json(BUNDLED_CONFIG)
    }

    pub fn cutting(&self) -> CuttingConfig {
        CuttingConfig {
            cut_after_ms: self.cut_after_ms,
            soft_cut_max_ms: self.soft_cut_max_ms,
            soft_cut_quiet_window_ms: self.soft_cut_quiet_window_ms,
            soft_cut_tail_guard_ms: self.soft_cut_tail_guard_ms,
            cut_min_silence_ms: self.cut_min_silence_ms,
            cut_silence_threshold: self.cut_silence_threshold,
        }
    }

    pub fn from_json(text: &str) -> AppResult<Self> {
        let config: Self = serde_json::from_str(text).map_err(|err| {
            AppError::validation(format!("the runtime configuration is not valid: {err}"))
        })?;
        if config.capture_chunk_ms == 0
            || config.double_tap_within_ms == 0
            || config.pause_check_ms == 0
            || config.idle_check_ms == 0
            || config.retention_prune_interval_ms == 0
            || config.llm_unload_poll_ms == 0
            || config.shortcut_command_timeout_ms == 0
        {
            return Err(AppError::validation(
                "the runtime configuration is not valid: times must be greater than zero",
            ));
        }
        config.cutting().validate()?;
        config.shortcut_recovery.validate()?;
        config.asr_fallback.validate()?;
        config.learning.validate()?;
        Ok(config)
    }
}
