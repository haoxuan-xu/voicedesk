use configuration::PackageConfig;
use dictation_types::{AppError, AppResult};
use serde::Deserialize;
use serde_json::{Value, from_str, from_value};

pub const BUNDLED_CONFIG: &str = include_str!("../pipeline.conf.json");

#[derive(Debug, Clone, PartialEq)]
pub struct PipelineConfig {
    pub correction: CorrectionTuning,
    pub mode: ModeTuning,
    pub partial: PartialTuning,
    pub continuation: ContinuationTuning,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContinuationTuning {
    /// Maximum milliseconds since the previous successful cursor insertion within which a new
    /// spaced-script dictation prepends a separating space; zero disables cross-utterance spacing.
    pub space_window_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartialTuning {
    /// Minimum milliseconds between consecutive pending-only partial emissions and live cursor
    /// rewrites; zero disables throttling. Committed `stable` advances are always emitted at once.
    pub min_interval_ms: u64,
    /// Milliseconds the recogniser waits for new audio before polling an active streaming session
    /// for asynchronous partial updates.
    pub poll_interval_ms: u64,
    /// Minimum milliseconds between consecutive speculative ahead previews for batch engines in
    /// live output mode; zero disables throttling. Ships at 750 ms because local int8 batch
    /// inference on 2-6 s draft audio takes ~350-650 ms: 750 ms keeps live screen updates near
    /// once per second while leaving CPU breathing room so previews do not saturate cores or
    /// queue-block stop finalization.
    pub ahead_interval_ms: u64,
}

impl PartialTuning {
    pub fn validate(&self) -> AppResult<()> {
        if self.poll_interval_ms == 0 {
            return Err(AppError::validation(
                "pollIntervalMs must be greater than zero",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModeTuning {
    /// Maximum wait, in milliseconds, for a non-streaming mode's language-model step before
    /// timing out.
    pub timeout_ms: u64,
    /// Maximum silence between consecutive streamed chunks, in milliseconds, for display-only
    /// streaming modes before timing out.
    pub stream_idle_timeout_ms: u64,
    /// Hard wall-clock cap, in milliseconds, for a display-only streaming mode even while chunks
    /// keep arriving.
    pub stream_max_duration_ms: u64,
    /// Maximum Unicode scalar values sent per language-model call for chunkable non-display modes
    /// (such as translation) so long recordings never exceed model output token limits or timeout.
    pub max_chunk_chars: usize,
}

impl ModeTuning {
    pub fn validate(&self) -> AppResult<()> {
        if self.timeout_ms == 0 {
            return Err(AppError::validation("timeoutMs must be greater than zero"));
        }
        if self.stream_idle_timeout_ms == 0 {
            return Err(AppError::validation(
                "streamIdleTimeoutMs must be greater than zero",
            ));
        }
        if self.stream_max_duration_ms < self.stream_idle_timeout_ms {
            return Err(AppError::validation(
                "streamMaxDurationMs must be at least streamIdleTimeoutMs",
            ));
        }
        if self.max_chunk_chars == 0 {
            return Err(AppError::validation(
                "maxChunkChars must be greater than zero",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CorrectionTuning {
    /// Maximum wait, in milliseconds, for a language-model correction reply before falling back
    /// to the cleaned text. Sized to match `mode.timeoutMs` because local 4B correction models
    /// take ~3 s per utterance on accelerated hardware and longer on CPU-only machines; a tight
    /// timeout silently discards finished work and falls back to uncorrected text.
    pub timeout_ms: u64,
    /// Upper bound on edited Unicode scalar values divided by the original text's scalar value
    /// count, in (0, 1]. Replies exceeding this ratio are discarded.
    pub max_change_ratio: f64,
    /// Cleaned inputs with fewer Unicode scalar values than this skip correction unless the
    /// request overrides it.
    pub skip_under_chars: usize,
    /// Maximum Unicode scalar values sent per language-model correction call so multi-minute
    /// dictations are split cleanly at sentence boundaries without truncating or timing out.
    pub max_chunk_chars: usize,
}

impl CorrectionTuning {
    pub fn validate(&self) -> AppResult<()> {
        if self.timeout_ms == 0 {
            return Err(AppError::validation("timeoutMs must be greater than zero"));
        }
        if !(self.max_change_ratio.is_finite()
            && self.max_change_ratio > 0.0
            && self.max_change_ratio <= 1.0)
        {
            return Err(AppError::validation(
                "maxChangeRatio must be above 0 and at most 1",
            ));
        }
        if self.max_chunk_chars == 0 {
            return Err(AppError::validation(
                "maxChunkChars must be greater than zero",
            ));
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ConfigFile {
    correction: CorrectionFile,
    mode: ModeFile,
    partial: PartialFile,
    continuation: ContinuationFile,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ContinuationFile {
    space_window_ms: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PartialFile {
    min_interval_ms: u64,
    poll_interval_ms: u64,
    ahead_interval_ms: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ModeFile {
    timeout_ms: u64,
    stream_idle_timeout_ms: u64,
    stream_max_duration_ms: u64,
    max_chunk_chars: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CorrectionFile {
    timeout_ms: u64,
    max_change_ratio: f64,
    skip_under_chars: usize,
    max_chunk_chars: usize,
}

/// Refuses positional arrays so every value must be named explicitly.
fn named_values(value: &Value, what: &str) -> AppResult<()> {
    if value.is_object() {
        Ok(())
    } else {
        Err(AppError::validation(format!(
            "{what} must be an object with a name for every value"
        )))
    }
}

impl PackageConfig for PipelineConfig {
    const NAME: &'static str = "pipeline";
    const BUNDLED: &'static str = BUNDLED_CONFIG;

    fn from_json(text: &str) -> AppResult<Self> {
        Self::from_json(text)
    }
}

impl PipelineConfig {
    pub fn bundled() -> AppResult<Self> {
        Self::from_json(BUNDLED_CONFIG)
    }

    pub fn from_json(text: &str) -> AppResult<Self> {
        let invalid =
            |err| AppError::validation(format!("the pipeline configuration is not valid: {err}"));
        let value: Value = from_str(text).map_err(invalid)?;
        named_values(&value, "the pipeline configuration")?;
        if let Some(group) = value.get("correction") {
            named_values(group, "correction")?;
        }
        if let Some(group) = value.get("mode") {
            named_values(group, "mode")?;
        }
        if let Some(group) = value.get("partial") {
            named_values(group, "partial")?;
        }
        if let Some(group) = value.get("continuation") {
            named_values(group, "continuation")?;
        }
        let file: ConfigFile = from_value(value).map_err(invalid)?;
        let correction = CorrectionTuning {
            timeout_ms: file.correction.timeout_ms,
            max_change_ratio: file.correction.max_change_ratio,
            skip_under_chars: file.correction.skip_under_chars,
            max_chunk_chars: file.correction.max_chunk_chars,
        };
        correction.validate().map_err(|err| {
            AppError::validation(format!(
                "the pipeline configuration is not valid: correction.{}",
                err.message
            ))
        })?;
        let mode = ModeTuning {
            timeout_ms: file.mode.timeout_ms,
            stream_idle_timeout_ms: file.mode.stream_idle_timeout_ms,
            stream_max_duration_ms: file.mode.stream_max_duration_ms,
            max_chunk_chars: file.mode.max_chunk_chars,
        };
        mode.validate().map_err(|err| {
            AppError::validation(format!(
                "the pipeline configuration is not valid: mode.{}",
                err.message
            ))
        })?;
        let partial = PartialTuning {
            min_interval_ms: file.partial.min_interval_ms,
            poll_interval_ms: file.partial.poll_interval_ms,
            ahead_interval_ms: file.partial.ahead_interval_ms,
        };
        partial.validate().map_err(|err| {
            AppError::validation(format!(
                "the pipeline configuration is not valid: partial.{}",
                err.message
            ))
        })?;
        let continuation = ContinuationTuning {
            space_window_ms: file.continuation.space_window_ms,
        };
        Ok(Self {
            correction,
            mode,
            partial,
            continuation,
        })
    }
}
