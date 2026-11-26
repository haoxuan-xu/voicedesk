//! The installable models: data read from the catalog file, never written into code.

use std::env::consts::{ARCH, OS};
use std::fs;
use std::path::Path;

use dictation_types::{
    AppError, AppResult, CloudAsrProviderDescriptor, LegacyCloudAsrModel, ModelDescriptor, ModelId,
    PlatformTarget, ProviderId,
};

use crate::catalog_file;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelCatalog {
    entries: Vec<ModelDescriptor>,
    cloud_asr_providers: Vec<CloudAsrProviderDescriptor>,
}

/// Usable as a folder name on every supported system, including not being a reserved device name.
fn is_folder_safe(id: &str) -> bool {
    let stem = id.split('.').next().unwrap_or(id).to_ascii_uppercase();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.ends_with(|ch: char| ch.is_ascii_digit() && ch != '0'));
    !id.is_empty()
        && !id.starts_with('.')
        && !id.ends_with('.')
        && !device
        && id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_'))
}

impl ModelCatalog {
    /// Every entry has to be valid, and no two IDs may differ only in letter case.
    pub fn new(entries: Vec<ModelDescriptor>) -> AppResult<Self> {
        Self::with_cloud_asr_providers(entries, Vec::new())
    }

    pub fn with_cloud_asr_providers(
        entries: Vec<ModelDescriptor>,
        cloud_asr_providers: Vec<CloudAsrProviderDescriptor>,
    ) -> AppResult<Self> {
        let mut seen: Vec<String> = Vec::new();
        for entry in &entries {
            entry.validate()?;
            let id = entry.id.as_str();
            if !is_folder_safe(id) {
                return Err(AppError::validation(format!(
                    "model id '{id}' may only use letters, digits, '.', '-' and '_', may not \
                     start or end with '.', and may not be a device name such as 'con'"
                )));
            }
            let key = id.to_ascii_lowercase();
            if seen.contains(&key) {
                return Err(AppError::validation(format!(
                    "the catalog lists the model '{id}' twice"
                )));
            }
            seen.push(key);
        }

        let mut seen_providers: Vec<String> = Vec::new();
        let mut seen_secret_keys: Vec<&str> = Vec::new();
        let mut seen_legacy_ids: Vec<String> = Vec::new();
        for provider in &cloud_asr_providers {
            provider.validate()?;
            let provider_key = provider.id.as_str().to_ascii_lowercase();
            if seen_providers.contains(&provider_key) {
                return Err(AppError::validation(format!(
                    "the catalog lists the cloud provider '{}' twice",
                    provider.id
                )));
            }
            seen_providers.push(provider_key);

            for secret_key in provider.all_secret_keys() {
                if seen_secret_keys.contains(&secret_key) {
                    return Err(AppError::validation(format!(
                        "cloud provider '{}' reuses secretKey '{secret_key}' already claimed by another provider",
                        provider.id
                    )));
                }
                seen_secret_keys.push(secret_key);
            }

            for legacy in &provider.legacy_models {
                let legacy_key = legacy.id.as_str().to_ascii_lowercase();
                if seen.contains(&legacy_key) {
                    return Err(AppError::validation(format!(
                        "cloud provider '{}' legacy model '{}' collides with a current model entry",
                        provider.id, legacy.id
                    )));
                }
                if seen_legacy_ids.contains(&legacy_key) {
                    return Err(AppError::validation(format!(
                        "legacy cloud model '{}' is claimed by more than one provider",
                        legacy.id
                    )));
                }
                seen_legacy_ids.push(legacy_key);
            }
        }

        Ok(Self {
            entries,
            cloud_asr_providers,
        })
    }

    pub fn from_json(text: &str) -> AppResult<Self> {
        let parsed = catalog_file::parse(text)?;
        Self::with_cloud_asr_providers(parsed.models, parsed.cloud_asr_providers)
    }

    pub fn load(path: &Path) -> AppResult<Self> {
        let text = fs::read_to_string(path).map_err(|err| {
            AppError::storage(format!(
                "failed to read the model catalog '{}': {err}",
                path.display()
            ))
        })?;
        Self::from_json(&text)
    }

    pub fn entries(&self) -> &[ModelDescriptor] {
        &self.entries
    }

    pub fn get(&self, id: &ModelId) -> Option<&ModelDescriptor> {
        self.entries.iter().find(|entry| &entry.id == id)
    }

    pub fn for_platform(&self, platform: PlatformTarget) -> Vec<&ModelDescriptor> {
        self.entries
            .iter()
            .filter(|entry| entry.supported_platforms.contains(&platform))
            .collect()
    }

    pub fn cloud_asr_providers(&self) -> &[CloudAsrProviderDescriptor] {
        &self.cloud_asr_providers
    }

    pub fn cloud_asr_provider(&self, id: &ProviderId) -> Option<&CloudAsrProviderDescriptor> {
        self.cloud_asr_providers
            .iter()
            .find(|provider| &provider.id == id)
    }

    pub fn cloud_asr_providers_for_platform(
        &self,
        platform: PlatformTarget,
    ) -> Vec<&CloudAsrProviderDescriptor> {
        self.cloud_asr_providers
            .iter()
            .filter(|provider| provider.supported_platforms.contains(&platform))
            .collect()
    }

    pub fn find_legacy_cloud_asr(
        &self,
        legacy_model_id: &str,
    ) -> Option<(&CloudAsrProviderDescriptor, &LegacyCloudAsrModel)> {
        let target = legacy_model_id.trim();
        if target.is_empty() {
            return None;
        }
        for provider in &self.cloud_asr_providers {
            if let Some(legacy) = provider
                .legacy_models
                .iter()
                .find(|entry| entry.id.as_str() == target)
            {
                return Some((provider, legacy));
            }
        }
        None
    }
}

/// `None` for a platform the catalog has no name for.
pub fn current_platform() -> Option<PlatformTarget> {
    let platform = match (OS, ARCH) {
        ("macos", "aarch64") => PlatformTarget::MacosArm64,
        ("macos", "x86_64") => PlatformTarget::MacosX64,
        ("windows", "x86_64") => PlatformTarget::WindowsX64,
        ("windows", "aarch64") => PlatformTarget::WindowsArm64,
        ("linux", "x86_64") => PlatformTarget::LinuxX64,
        ("linux", "aarch64") => PlatformTarget::LinuxArm64,
        ("ios", "aarch64") => PlatformTarget::IosArm64,
        ("android", "aarch64") => PlatformTarget::AndroidArm64,
        _ => return None,
    };
    Some(platform)
}
