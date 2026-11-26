use std::collections::BTreeMap;
use std::num::NonZero;
use std::thread::available_parallelism;

use configuration::PackageConfig;
use dictation_types::{AppError, AppResult, ProviderId};
use serde::Deserialize;
use serde_json::{Value, from_str, from_value};

pub const BUNDLED_CONFIG: &str = include_str!("../llm-local.conf.json");

/// Operating system keys accepted under `executionProviders`, matching `std::env::consts::OS`.
const KNOWN_PLATFORMS: &[&str] = &["macos", "windows", "linux", "ios", "android"];

#[derive(Debug, Clone, PartialEq)]
pub struct LlmLocalConfig {
    /// Maximum wait, in milliseconds, for the helper process to finish the initial protocol
    /// handshake after starting.
    pub handshake_timeout_ms: u64,
    /// Maximum wait, in milliseconds, for a lightweight helper process to answer an availability
    /// query.
    pub availability_timeout_ms: u64,
    /// Maximum wait, in milliseconds, for a local model helper to load model weights into memory.
    pub load_timeout_ms: u64,
    /// Maximum silent gap, in milliseconds, while waiting for the next protocol message during
    /// a completion stream.
    pub idle_timeout_ms: u64,
    /// Share of logical processors allocated to local inference, in `(0, 1]`.
    pub thread_share: f32,
    /// Sliding token window evaluated by repetition and presence penalties.
    pub penalty_last_n: i32,
    /// Compute device per engine id for the current platform.
    pub execution_providers: BTreeMap<String, String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ConfigFile {
    handshake_timeout_ms: u64,
    availability_timeout_ms: u64,
    load_timeout_ms: u64,
    idle_timeout_ms: u64,
    thread_share: f32,
    penalty_last_n: i32,
    execution_providers: BTreeMap<String, BTreeMap<String, String>>,
}

impl PackageConfig for LlmLocalConfig {
    const NAME: &'static str = "llm-local";
    const BUNDLED: &'static str = BUNDLED_CONFIG;

    fn from_json(text: &str) -> AppResult<Self> {
        Self::from_json(text)
    }
}

fn validate_provider_map(engines: &BTreeMap<String, String>, prefix: &str) -> AppResult<()> {
    if engines.is_empty() {
        return Err(AppError::validation(format!(
            "{prefix} must configure at least one engine"
        )));
    }
    for (engine, provider) in engines {
        if engine.is_empty() || engine.trim() != engine || engine.chars().any(char::is_control) {
            return Err(AppError::validation(format!(
                "{prefix} keys must be plain, trimmed, non-empty engine names"
            )));
        }
        if provider.trim().is_empty() || provider.chars().any(char::is_control) {
            return Err(AppError::validation(format!(
                "{prefix}.{engine} must be a plain, non-empty name"
            )));
        }
    }
    Ok(())
}

impl LlmLocalConfig {
    pub fn bundled() -> AppResult<Self> {
        Self::from_json(BUNDLED_CONFIG)
    }

    /// Reads the bundled configuration for `platform`, using `std::env::consts::OS` naming.
    pub fn bundled_for_platform(platform: &str) -> AppResult<Self> {
        Self::from_json_for_platform(BUNDLED_CONFIG, platform)
    }

    pub fn from_json(text: &str) -> AppResult<Self> {
        Self::from_json_for_platform(text, std::env::consts::OS)
    }

    pub fn from_json_for_platform(text: &str, platform: &str) -> AppResult<Self> {
        let invalid =
            |err| AppError::validation(format!("the llm-local configuration is not valid: {err}"));
        let value: Value = from_str(text).map_err(invalid)?;
        if !value.is_object() {
            return Err(AppError::validation(
                "the llm-local configuration must be an object with a name for every value",
            ));
        }
        let mut file: ConfigFile = from_value(value).map_err(invalid)?;
        if file.execution_providers.is_empty() {
            return Err(AppError::validation(
                "executionProviders must configure at least one platform",
            ));
        }
        for (name, engines) in &file.execution_providers {
            if !KNOWN_PLATFORMS.contains(&name.as_str()) {
                return Err(AppError::validation(format!(
                    "executionProviders.{name} names an unknown platform"
                )));
            }
            validate_provider_map(engines, &format!("executionProviders.{name}"))?;
        }
        let execution_providers = file.execution_providers.remove(platform).ok_or_else(|| {
            AppError::validation(format!(
                "executionProviders has no entry for platform '{platform}'"
            ))
        })?;
        let config = Self {
            handshake_timeout_ms: file.handshake_timeout_ms,
            availability_timeout_ms: file.availability_timeout_ms,
            load_timeout_ms: file.load_timeout_ms,
            idle_timeout_ms: file.idle_timeout_ms,
            thread_share: file.thread_share,
            penalty_last_n: file.penalty_last_n,
            execution_providers,
        };
        config.validate()?;
        Ok(config)
    }

    pub fn execution_provider_for(&self, engine: &ProviderId) -> AppResult<&str> {
        self.execution_providers
            .get(engine.as_str())
            .map(String::as_str)
            .ok_or_else(|| {
                AppError::validation(format!(
                    "no execution provider is configured for local LLM engine '{engine}'"
                ))
            })
    }

    /// Returns a copy whose availability wait uses [`Self::load_timeout_ms`] for helpers that
    /// load weight files on first readiness check.
    pub fn for_model_load(&self) -> Self {
        Self {
            availability_timeout_ms: self.load_timeout_ms,
            ..self.clone()
        }
    }

    /// Thread count for local inference, at least one.
    pub fn threads(&self) -> u32 {
        let processors = available_parallelism().map_or(1, NonZero::get);
        let count = ((processors as f32 * self.thread_share).round() as usize).clamp(1, processors);
        u32::try_from(count).unwrap_or(1)
    }

    pub fn validate(&self) -> AppResult<()> {
        if self.handshake_timeout_ms == 0 {
            return Err(AppError::validation(
                "handshakeTimeoutMs must be greater than zero",
            ));
        }
        if self.availability_timeout_ms == 0 {
            return Err(AppError::validation(
                "availabilityTimeoutMs must be greater than zero",
            ));
        }
        if self.load_timeout_ms == 0 {
            return Err(AppError::validation(
                "loadTimeoutMs must be greater than zero",
            ));
        }
        if self.idle_timeout_ms == 0 {
            return Err(AppError::validation(
                "idleTimeoutMs must be greater than zero",
            ));
        }
        if !(self.thread_share.is_finite() && self.thread_share > 0.0 && self.thread_share <= 1.0) {
            return Err(AppError::validation(
                "threadShare must be above 0 and at most 1",
            ));
        }
        if self.penalty_last_n <= 0 {
            return Err(AppError::validation(
                "penaltyLastN must be greater than zero",
            ));
        }
        validate_provider_map(&self.execution_providers, "execution_providers")?;
        Ok(())
    }
}
