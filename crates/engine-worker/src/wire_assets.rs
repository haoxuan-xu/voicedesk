//! Wire types for macOS system speech asset status, installation, progress, cancellation, and
//! reservation slot management.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct AssetStatusRequest {
    pub locales: Vec<String>,
    pub worker_parent_check_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct InstallAssetRequest {
    pub locale: String,
    pub worker_parent_check_ms: u64,
    pub progress_poll_ms: u64,
    pub zero_progress_indeterminate_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ReleaseAssetRequest {
    pub locale: String,
    pub worker_parent_check_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SystemSpeechAssetState {
    Installed,
    Downloadable,
    Downloading,
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SystemSpeechLocaleStatus {
    pub locale: String,
    pub resolved_locale: Option<String>,
    pub state: SystemSpeechAssetState,
    pub reserved: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SystemSpeechAssetStatus {
    pub available: bool,
    pub max_reserved_locales: usize,
    pub reserved_locales: Vec<String>,
    pub locales: Vec<SystemSpeechLocaleStatus>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SystemSpeechAssetProgress {
    pub locale: String,
    pub completed_units: u64,
    pub total_units: u64,
    pub percent: Option<u8>,
    pub indeterminate: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SystemSpeechAssetInstalled {
    pub locale: String,
    pub resolved_locale: String,
    pub reserved_locales: Vec<String>,
    pub max_reserved_locales: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SystemSpeechAssetReleased {
    pub locale: String,
    pub released: bool,
    pub reserved_locales: Vec<String>,
    pub max_reserved_locales: usize,
}
