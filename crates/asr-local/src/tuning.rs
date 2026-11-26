use std::collections::BTreeMap;
use std::num::NonZero;
use std::thread::available_parallelism;
use std::time::Duration;

use configuration::PackageConfig;
use dictation_types::{AppError, AppResult, ProviderId};
use serde::Deserialize;
use serde_json::{Value, from_str, from_value};

pub const BUNDLED_CONFIG: &str = include_str!("../asr-local.conf.json");

/// Operating system keys accepted under `executionProviders`, matching `std::env::consts::OS`.
const KNOWN_PLATFORMS: &[&str] = &["macos", "windows", "linux", "ios", "android"];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ConfigFile {
    thread_share: f32,
    execution_providers: BTreeMap<String, BTreeMap<String, String>>,
    load_timeout_ms: u64,
    recognition_timeout: RecognitionTimeoutFile,
    worker_parent_check_ms: u64,
    partial_min_interval_ms: u64,
    system_speech_assets: SystemSpeechAssetsFile,
    diarization: DiarizationFile,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SystemSpeechAssetsFile {
    query_timeout_ms: u64,
    release_timeout_ms: u64,
    install_timeout_ms: u64,
    cancel_grace_ms: u64,
    progress_poll_ms: u64,
    zero_progress_indeterminate_ms: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RecognitionTimeoutFile {
    base_ms: u64,
    audio_multiplier: f64,
    max_ms: u64,
    cancel_grace_ms: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RecognitionTimeoutTuning {
    /// Minimum time allowed for a single recognition or streaming start/finish, in milliseconds.
    pub base_ms: u64,
    /// Additional wait proportional to the audio's length (`base_ms + audio_ms * audio_multiplier`),
    /// capped at `max_ms`.
    pub audio_multiplier: f64,
    /// Upper cap on any single recognition wait, in milliseconds.
    pub max_ms: u64,
    /// Grace window in milliseconds to wait for a worker to honour an in-band cancel before
    /// killing the subprocess.
    pub cancel_grace_ms: u64,
}

impl RecognitionTimeoutTuning {
    pub fn validate(&self) -> AppResult<()> {
        if self.base_ms == 0 {
            return Err(AppError::validation(
                "recognitionTimeout.baseMs must be greater than zero",
            ));
        }
        if !(self.audio_multiplier.is_finite() && self.audio_multiplier >= 0.0) {
            return Err(AppError::validation(
                "recognitionTimeout.audioMultiplier must be a finite non-negative number",
            ));
        }
        if self.max_ms < self.base_ms {
            return Err(AppError::validation(
                "recognitionTimeout.maxMs must be at least recognitionTimeout.baseMs",
            ));
        }
        if self.cancel_grace_ms == 0 {
            return Err(AppError::validation(
                "recognitionTimeout.cancelGraceMs must be greater than zero",
            ));
        }
        Ok(())
    }

    /// Time limit for recognising `samples` mono PCM frames at `sample_rate_hz`.
    pub fn limit_for_samples(&self, samples: usize, sample_rate_hz: u32) -> Duration {
        let audio_ms = if sample_rate_hz == 0 {
            0
        } else {
            (samples as u64).saturating_mul(1_000) / u64::from(sample_rate_hz)
        };
        let extra = (audio_ms as f64 * self.audio_multiplier).ceil();
        let extra_ms = if extra.is_finite() && extra >= 0.0 {
            extra.min(u64::MAX as f64) as u64
        } else {
            self.max_ms
        };
        Duration::from_millis(self.base_ms.saturating_add(extra_ms).min(self.max_ms))
    }

    pub fn cancel_grace(&self) -> Duration {
        Duration::from_millis(self.cancel_grace_ms)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemSpeechAssetTuning {
    /// Overall time limit for querying system speech asset status, in milliseconds.
    pub query_timeout_ms: u64,
    /// Overall time limit for releasing a reserved system speech locale, in milliseconds.
    pub release_timeout_ms: u64,
    /// Overall time limit for downloading and installing one system speech asset, in milliseconds.
    pub install_timeout_ms: u64,
    /// Grace window in milliseconds to wait for an in-band cancel reply before killing the helper.
    pub cancel_grace_ms: u64,
    /// Interval in milliseconds between fallback progress polls in the helper during install.
    pub progress_poll_ms: u64,
    /// Duration in milliseconds that an install may stay at zero determinate progress before
    /// being reported to the UI as indeterminate.
    pub zero_progress_indeterminate_ms: u64,
}

impl SystemSpeechAssetTuning {
    pub fn validate(&self) -> AppResult<()> {
        if self.query_timeout_ms == 0 {
            return Err(AppError::validation(
                "systemSpeechAssets.queryTimeoutMs must be greater than zero",
            ));
        }
        if self.release_timeout_ms == 0 {
            return Err(AppError::validation(
                "systemSpeechAssets.releaseTimeoutMs must be greater than zero",
            ));
        }
        if self.install_timeout_ms == 0 {
            return Err(AppError::validation(
                "systemSpeechAssets.installTimeoutMs must be greater than zero",
            ));
        }
        if self.cancel_grace_ms == 0 {
            return Err(AppError::validation(
                "systemSpeechAssets.cancelGraceMs must be greater than zero",
            ));
        }
        if self.progress_poll_ms == 0 {
            return Err(AppError::validation(
                "systemSpeechAssets.progressPollMs must be greater than zero",
            ));
        }
        if self.zero_progress_indeterminate_ms == 0 {
            return Err(AppError::validation(
                "systemSpeechAssets.zeroProgressIndeterminateMs must be greater than zero",
            ));
        }
        Ok(())
    }

    pub fn query_timeout(&self) -> Duration {
        Duration::from_millis(self.query_timeout_ms)
    }

    pub fn release_timeout(&self) -> Duration {
        Duration::from_millis(self.release_timeout_ms)
    }

    pub fn install_timeout(&self) -> Duration {
        Duration::from_millis(self.install_timeout_ms)
    }

    pub fn cancel_grace(&self) -> Duration {
        Duration::from_millis(self.cancel_grace_ms)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DiarizationFile {
    cluster_threshold: f32,
    min_duration_on_secs: f32,
    min_duration_off_secs: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DiarizationTuning {
    /// Distance threshold used when no speaker count hint is given. Smaller values split into
    /// more speakers; larger values merge into fewer.
    pub cluster_threshold: f32,
    /// Segments shorter than this many seconds are discarded; zero keeps all segments.
    pub min_duration_on_secs: f32,
    /// Gaps shorter than this many seconds between segments of the same speaker are merged.
    pub min_duration_off_secs: f32,
}

impl DiarizationTuning {
    pub fn validate(&self) -> AppResult<()> {
        if !(self.cluster_threshold.is_finite() && self.cluster_threshold > 0.0) {
            return Err(AppError::validation(
                "diarization.clusterThreshold must be a finite number greater than zero",
            ));
        }
        if !(self.min_duration_on_secs.is_finite() && self.min_duration_on_secs >= 0.0) {
            return Err(AppError::validation(
                "diarization.minDurationOnSecs must be a finite non-negative number",
            ));
        }
        if !(self.min_duration_off_secs.is_finite() && self.min_duration_off_secs >= 0.0) {
            return Err(AppError::validation(
                "diarization.minDurationOffSecs must be a finite non-negative number",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RecognitionTuning {
    /// Share of logical processors, in (0, 1]. More is not always faster: slow cores hold
    /// fast ones back.
    pub thread_share: f32,
    /// Compute device per engine id (processor, graphics chip) for the current platform.
    /// Every engine must be listed here before it can be loaded.
    pub execution_providers: BTreeMap<String, String>,
    /// Only engines that can be stopped mid-load, such as one in a worker process, honour it.
    pub load_timeout_ms: u64,
    /// Per-recognition time limits and graceful cancellation wait for worker processes.
    pub recognition_timeout: RecognitionTimeoutTuning,
    /// How often a worker checks its parent is alive, so a worker stuck in the engine does
    /// not outlive it.
    pub worker_parent_check_ms: u64,
    /// Minimum milliseconds between consecutive partial updates from a streaming worker;
    /// zero disables throttling.
    pub partial_min_interval_ms: u64,
    /// Time limits and progress polling interval for system speech asset operations.
    pub system_speech_assets: SystemSpeechAssetTuning,
    pub diarization: DiarizationTuning,
}

impl PackageConfig for RecognitionTuning {
    const NAME: &'static str = "asr-local";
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

impl RecognitionTuning {
    pub fn bundled() -> AppResult<Self> {
        Self::from_json(BUNDLED_CONFIG)
    }

    /// Reads the bundled configuration for `platform`, using `std::env::consts::OS` naming.
    pub fn bundled_for_platform(platform: &str) -> AppResult<Self> {
        Self::from_json_for_platform(BUNDLED_CONFIG, platform)
    }

    /// Every value is required; missing, unknown or out-of-range values are errors.
    pub fn from_json(text: &str) -> AppResult<Self> {
        Self::from_json_for_platform(text, std::env::consts::OS)
    }

    /// Reads the configuration, validating every platform entry under `executionProviders` before
    /// selecting `platform`.
    pub fn from_json_for_platform(text: &str, platform: &str) -> AppResult<Self> {
        let invalid = |err| {
            AppError::validation(format!("the recognition configuration is not valid: {err}"))
        };
        let value: Value = from_str(text).map_err(invalid)?;
        if !value.is_object() {
            return Err(AppError::validation(
                "the recognition configuration must be an object with a name for every value",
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
        let tuning = Self {
            thread_share: file.thread_share,
            execution_providers,
            load_timeout_ms: file.load_timeout_ms,
            recognition_timeout: RecognitionTimeoutTuning {
                base_ms: file.recognition_timeout.base_ms,
                audio_multiplier: file.recognition_timeout.audio_multiplier,
                max_ms: file.recognition_timeout.max_ms,
                cancel_grace_ms: file.recognition_timeout.cancel_grace_ms,
            },
            worker_parent_check_ms: file.worker_parent_check_ms,
            partial_min_interval_ms: file.partial_min_interval_ms,
            system_speech_assets: SystemSpeechAssetTuning {
                query_timeout_ms: file.system_speech_assets.query_timeout_ms,
                release_timeout_ms: file.system_speech_assets.release_timeout_ms,
                install_timeout_ms: file.system_speech_assets.install_timeout_ms,
                cancel_grace_ms: file.system_speech_assets.cancel_grace_ms,
                progress_poll_ms: file.system_speech_assets.progress_poll_ms,
                zero_progress_indeterminate_ms: file
                    .system_speech_assets
                    .zero_progress_indeterminate_ms,
            },
            diarization: DiarizationTuning {
                cluster_threshold: file.diarization.cluster_threshold,
                min_duration_on_secs: file.diarization.min_duration_on_secs,
                min_duration_off_secs: file.diarization.min_duration_off_secs,
            },
        };
        tuning.validate()?;
        Ok(tuning)
    }

    /// Compute device configured for `engine`. Fails with a validation error naming `engine`
    /// when it has no entry in [`Self::execution_providers`].
    pub fn execution_provider_for(&self, engine: &ProviderId) -> AppResult<&str> {
        self.execution_providers
            .get(engine.as_str())
            .map(String::as_str)
            .ok_or_else(|| {
                AppError::validation(format!(
                    "no execution provider is configured for engine '{engine}'"
                ))
            })
    }

    pub fn validate(&self) -> AppResult<()> {
        if !(self.thread_share > 0.0 && self.thread_share <= 1.0) {
            return Err(AppError::validation(
                "thread_share must be above 0 and at most 1",
            ));
        }
        validate_provider_map(&self.execution_providers, "execution_providers")?;
        if self.load_timeout_ms == 0 {
            return Err(AppError::validation(
                "load_timeout_ms must be greater than zero",
            ));
        }
        self.recognition_timeout.validate()?;
        if self.worker_parent_check_ms == 0 {
            return Err(AppError::validation(
                "worker_parent_check_ms must be greater than zero",
            ));
        }
        self.system_speech_assets.validate()?;
        self.diarization.validate()?;
        Ok(())
    }

    /// At least one.
    pub fn threads(&self) -> usize {
        let processors = available_parallelism().map_or(1, NonZero::get);
        ((processors as f32 * self.thread_share).round() as usize).clamp(1, processors)
    }
}
