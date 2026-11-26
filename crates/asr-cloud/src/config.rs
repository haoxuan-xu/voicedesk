use std::time::Duration;

use configuration::PackageConfig;
use dictation_types::{AppError, AppResult};
use serde::Deserialize;
use serde_json::{Value, from_str, from_value};

pub const BUNDLED_CONFIG: &str = include_str!("../asr-cloud.conf.json");

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ConfigFile {
    connect_timeout_ms: u64,
    trailing_silence_ms: u64,
    finalize_timeout_ms: u64,
    audio_chunk_ms: u64,
    keepalive_interval_ms: u64,
    default_hotword_weight: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudAsrConfig {
    /// Maximum wait, in milliseconds, to open the remote session and send the start message.
    pub connect_timeout_ms: u64,
    /// Trailing silence, in milliseconds, appended before requesting finalization so the
    /// remote recognizer commits the last spoken words.
    pub trailing_silence_ms: u64,
    /// Maximum wait, in milliseconds, for finalization to complete after requesting it.
    pub finalize_timeout_ms: u64,
    /// Target duration, in milliseconds, of each outbound binary audio frame.
    pub audio_chunk_ms: u64,
    /// Idle interval, in milliseconds, between keepalive frames when no audio is sent.
    pub keepalive_interval_ms: u64,
    /// Fallback integer weight used for weighted hotword protocols when a dictionary term
    /// does not specify a weight.
    pub default_hotword_weight: u32,
}

impl PackageConfig for CloudAsrConfig {
    const NAME: &'static str = "asr-cloud";
    const BUNDLED: &'static str = BUNDLED_CONFIG;

    fn from_json(text: &str) -> AppResult<Self> {
        Self::from_json(text)
    }
}

impl CloudAsrConfig {
    pub fn bundled() -> AppResult<Self> {
        Self::from_json(BUNDLED_CONFIG)
    }

    /// Every value is required; missing, unknown or out-of-range values are errors.
    pub fn from_json(text: &str) -> AppResult<Self> {
        let invalid = |err| {
            AppError::validation(format!(
                "the cloud recognition configuration is not valid: {err}"
            ))
        };
        let value: Value = from_str(text).map_err(invalid)?;
        if !value.is_object() {
            return Err(AppError::validation(
                "the cloud recognition configuration must be an object with a name for every value",
            ));
        }
        let file: ConfigFile = from_value(value).map_err(invalid)?;
        let config = Self {
            connect_timeout_ms: file.connect_timeout_ms,
            trailing_silence_ms: file.trailing_silence_ms,
            finalize_timeout_ms: file.finalize_timeout_ms,
            audio_chunk_ms: file.audio_chunk_ms,
            keepalive_interval_ms: file.keepalive_interval_ms,
            default_hotword_weight: file.default_hotword_weight,
        };
        config.validate()?;
        Ok(config)
    }

    pub fn validate(&self) -> AppResult<()> {
        if self.connect_timeout_ms == 0 {
            return Err(AppError::validation(
                "connectTimeoutMs must be greater than zero",
            ));
        }
        if self.finalize_timeout_ms == 0 {
            return Err(AppError::validation(
                "finalizeTimeoutMs must be greater than zero",
            ));
        }
        if self.audio_chunk_ms == 0 {
            return Err(AppError::validation(
                "audioChunkMs must be greater than zero",
            ));
        }
        if self.keepalive_interval_ms == 0 {
            return Err(AppError::validation(
                "keepaliveIntervalMs must be greater than zero",
            ));
        }
        if self.default_hotword_weight == 0 {
            return Err(AppError::validation(
                "defaultHotwordWeight must be greater than zero",
            ));
        }
        Ok(())
    }

    pub(crate) fn connect_timeout(&self) -> Duration {
        Duration::from_millis(self.connect_timeout_ms)
    }

    pub(crate) fn finalize_timeout(&self) -> Duration {
        Duration::from_millis(self.finalize_timeout_ms)
    }

    pub(crate) fn keepalive_interval(&self) -> Duration {
        Duration::from_millis(self.keepalive_interval_ms)
    }
}
