use std::time::Duration;

use configuration::PackageConfig;
use dictation_types::{AppError, AppResult};
use serde::Deserialize;
use serde_json::{Value, from_str, from_value};

pub const BUNDLED_CONFIG: &str = include_str!("../llm-cloud.conf.json");

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ConfigFile {
    connect_timeout_ms: u64,
    read_timeout_ms: u64,
    max_retries: u32,
    retry_base_delay_ms: u64,
    retry_max_delay_ms: u64,
    probe_timeout_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudLlmConfig {
    /// Maximum wait, in milliseconds, to establish the remote HTTP connection.
    pub connect_timeout_ms: u64,
    /// Maximum idle wait, in milliseconds, for response headers or the next streamed chunk.
    pub read_timeout_ms: u64,
    /// Maximum retry attempts after the initial request on retryable failures before any output
    /// chunk has been emitted.
    pub max_retries: u32,
    /// Initial exponential backoff delay, in milliseconds, before retrying a failed request.
    pub retry_base_delay_ms: u64,
    /// Upper bound, in milliseconds, for any single retry wait (including server hints).
    pub retry_max_delay_ms: u64,
    /// Overall wall-clock timeout, in milliseconds, for a single connectivity probe.
    pub probe_timeout_ms: u64,
}

impl PackageConfig for CloudLlmConfig {
    const NAME: &'static str = "llm-cloud";
    const BUNDLED: &'static str = BUNDLED_CONFIG;

    fn from_json(text: &str) -> AppResult<Self> {
        Self::from_json(text)
    }
}

impl CloudLlmConfig {
    pub fn bundled() -> AppResult<Self> {
        Self::from_json(BUNDLED_CONFIG)
    }

    /// Every value is required; missing, unknown, or out-of-range values are errors.
    pub fn from_json(text: &str) -> AppResult<Self> {
        let invalid = |err| {
            AppError::validation(format!(
                "the cloud language-model configuration is not valid: {err}"
            ))
        };
        let value: Value = from_str(text).map_err(invalid)?;
        if !value.is_object() {
            return Err(AppError::validation(
                "the cloud language-model configuration must be an object with a name for every value",
            ));
        }
        let file: ConfigFile = from_value(value).map_err(invalid)?;
        let config = Self {
            connect_timeout_ms: file.connect_timeout_ms,
            read_timeout_ms: file.read_timeout_ms,
            max_retries: file.max_retries,
            retry_base_delay_ms: file.retry_base_delay_ms,
            retry_max_delay_ms: file.retry_max_delay_ms,
            probe_timeout_ms: file.probe_timeout_ms,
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
        if self.read_timeout_ms == 0 {
            return Err(AppError::validation(
                "readTimeoutMs must be greater than zero",
            ));
        }
        if self.retry_base_delay_ms == 0 {
            return Err(AppError::validation(
                "retryBaseDelayMs must be greater than zero",
            ));
        }
        if self.retry_max_delay_ms < self.retry_base_delay_ms {
            return Err(AppError::validation(
                "retryMaxDelayMs must be greater than or equal to retryBaseDelayMs",
            ));
        }
        if self.probe_timeout_ms == 0 {
            return Err(AppError::validation(
                "probeTimeoutMs must be greater than zero",
            ));
        }
        Ok(())
    }

    pub(crate) fn for_probe(&self) -> Self {
        let mut copy = self.clone();
        copy.max_retries = 0;
        copy.connect_timeout_ms = copy.connect_timeout_ms.min(copy.probe_timeout_ms);
        copy.read_timeout_ms = copy.read_timeout_ms.min(copy.probe_timeout_ms);
        copy
    }

    pub(crate) fn probe_timeout(&self) -> Duration {
        Duration::from_millis(self.probe_timeout_ms)
    }

    pub(crate) fn connect_timeout(&self) -> Duration {
        Duration::from_millis(self.connect_timeout_ms)
    }

    pub(crate) fn read_timeout(&self) -> Duration {
        Duration::from_millis(self.read_timeout_ms)
    }

    pub(crate) fn retry_delay(&self, attempt: u32, server_hint: Option<Duration>) -> Duration {
        let cap = Duration::from_millis(self.retry_max_delay_ms);
        if let Some(hint) = server_hint {
            return hint.min(cap);
        }
        let factor = 1u64.checked_shl(attempt).unwrap_or(u64::MAX);
        let delay_ms = self
            .retry_base_delay_ms
            .saturating_mul(factor)
            .min(self.retry_max_delay_ms);
        Duration::from_millis(delay_ms)
    }
}
