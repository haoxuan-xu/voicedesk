//! User-defined HTTP language model records and validation (custom cloud APIs and local model
//! servers). API keys are stored exclusively in the host OS `SecretStore`; only the keychain
//! account name (`secretKey`) is persisted in `settings.json`.

#[cfg(test)]
mod migration_tests;
#[cfg(test)]
mod preset_params_tests;
pub(crate) mod probe;
mod store;
#[cfg(test)]
mod tests;

use crate::LlmPresetConfig;
use dictation_types::{
    AppError, AppResult, LlmCapability, ModelDescriptor, ModelId, ModelKind, PlatformTarget,
    ProviderId,
};
use llm_cloud::{model_facts, normalize_chat_completions_endpoint};
use serde::{Deserialize, Deserializer, Serialize};

pub(crate) use self::probe::ProbeSlot;
pub(super) use self::store::{delete_custom_llm, load_and_migrate_custom_llms, upsert_custom_llm};

pub(super) const CUSTOM_LLMS_KEY: &str = "customLlmModels";
pub(super) const LEGACY_CLOUD_LLM_MIGRATED_KEY: &str = "legacyCloudLlmMigrated";
pub(super) const CUSTOM_LLM_ENGINE: &str = "custom-llm";

/// Normalizes missing, `null`, or blank saved display names to `None` so callers fall back to
/// `remote_model` dynamically at display time.
fn deserialize_optional_name<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: Deserializer<'de>,
{
    let raw = Option::<String>::deserialize(deserializer)?;
    Ok(raw.and_then(|value| {
        let trimmed = value.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_owned())
    }))
}

/// User-defined HTTP language model stored in `settings.json` (never holds secret values).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SavedCustomLlm {
    pub id: String,
    /// Optional user-chosen display name; `None` displays `remote_model` dynamically.
    #[serde(default, deserialize_with = "deserialize_optional_name")]
    pub name: Option<String>,
    #[serde(default)]
    pub preset_id: Option<String>,
    pub endpoint: String,
    pub remote_model: String,
    /// Account key inside `SecretStore` when an API key is configured; `None` for unauthenticated
    /// endpoints such as local model servers.
    #[serde(default)]
    pub secret_key: Option<String>,
    pub capabilities: Vec<String>,
}

/// Extra parameters attached to a shipped preset that apply only while an entry still targets
/// that preset's normalized endpoint and default model.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct PresetParams {
    pub(super) max_context_tokens: Option<u32>,
    pub(super) reasoning_effort: Option<String>,
}

/// Resolves preset extra parameters shared by both runtime requests and connectivity probes.
///
/// Extra parameters apply only when `preset_id` names a known preset and both the normalized
/// endpoint and trimmed model name match that preset's defaults.
pub(super) fn resolve_preset_params(
    presets: &[LlmPresetConfig],
    preset_id: Option<&str>,
    endpoint: &str,
    remote_model: &str,
) -> PresetParams {
    let Some(preset_id) = preset_id.map(str::trim).filter(|value| !value.is_empty()) else {
        return PresetParams::default();
    };
    let Some(preset) = presets.iter().find(|preset| preset.id == preset_id) else {
        return PresetParams::default();
    };
    if remote_model.chars().any(char::is_control) {
        return PresetParams::default();
    }
    let model = remote_model.trim();
    let preset_model = preset.recommended_model.trim();
    if model.is_empty() || preset_model.is_empty() || model != preset_model {
        return PresetParams::default();
    }
    let Ok(normalized_endpoint) = normalize_chat_completions_endpoint(endpoint) else {
        return PresetParams::default();
    };
    let Ok(normalized_preset_endpoint) = normalize_chat_completions_endpoint(&preset.endpoint)
    else {
        return PresetParams::default();
    };
    if normalized_endpoint != normalized_preset_endpoint {
        return PresetParams::default();
    }
    PresetParams {
        max_context_tokens: preset.max_context_tokens,
        reasoning_effort: preset
            .reasoning_effort
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(ToOwned::to_owned),
    }
}

/// Payload sent by the desktop UI when creating or updating a custom language model.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SaveCustomLlmInput {
    /// `None` creates a new entry; `Some(id)` updates an existing custom model.
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub preset_id: Option<String>,
    pub endpoint: String,
    pub remote_model: String,
    /// Optional raw API key to write to the OS `SecretStore`. Never echoed back or written to
    /// `settings.json`.
    #[serde(default)]
    pub api_key: Option<String>,
    /// Removes any existing credential from the OS `SecretStore` when editing.
    #[serde(default)]
    pub clear_api_key: bool,
    pub capabilities: Vec<String>,
}

impl SavedCustomLlm {
    /// Display name shown in lists and pickers: the user's explicit name, or `remote_model` when
    /// left blank.
    pub(crate) fn effective_name(&self) -> String {
        self.name
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| self.remote_model.trim())
            .to_owned()
    }

    /// Validates the saved configuration and builds the runtime `ModelDescriptor` consumed by
    /// `llm-cloud` and `runtime`.
    pub(crate) fn to_descriptor(&self, presets: &[LlmPresetConfig]) -> AppResult<ModelDescriptor> {
        let id = validate_model_id(&self.id)?;
        let remote_model = validate_plain_required("remoteModel", &self.remote_model)?;
        let endpoint = normalize_chat_completions_endpoint(&self.endpoint)?;
        let custom_name = match self.name.as_deref() {
            Some(raw) => normalize_optional_name(raw)?,
            None => None,
        };
        let display_name = custom_name.unwrap_or_else(|| remote_model.clone());
        let capabilities = parse_capabilities(&self.capabilities)?;
        let secret_key = self
            .secret_key
            .as_deref()
            .map(validate_secret_key_name)
            .transpose()?;
        let preset_params =
            resolve_preset_params(presets, self.preset_id.as_deref(), &endpoint, &remote_model);
        let reasoning_effort = preset_params
            .reasoning_effort
            .as_deref()
            .map(|raw| validate_plain_required("reasoningEffort", raw))
            .transpose()?;

        let mut engine_settings = vec![
            (
                model_facts::PROTOCOL.to_owned(),
                model_facts::PROTOCOL_CHAT_COMPLETIONS_HTTP.to_owned(),
            ),
            (model_facts::ENDPOINT.to_owned(), endpoint),
            (model_facts::REMOTE_MODEL.to_owned(), remote_model),
            (model_facts::SECRET_OPTIONAL.to_owned(), "true".to_owned()),
        ];
        if let Some(key) = secret_key {
            engine_settings.push((model_facts::SECRET_KEY.to_owned(), key));
        }
        if let Some(tokens) = preset_params.max_context_tokens {
            engine_settings.push((
                model_facts::MAX_CONTEXT_TOKENS.to_owned(),
                tokens.to_string(),
            ));
        }
        if let Some(effort) = reasoning_effort {
            engine_settings.push((model_facts::REASONING_EFFORT.to_owned(), effort));
        }

        let descriptor = ModelDescriptor {
            id: ModelId::new(id),
            name: display_name,
            kind: ModelKind::Llm,
            engine: ProviderId::new(CUSTOM_LLM_ENGINE),
            group: None,
            license: None,
            capabilities,
            recommended_for: Vec::new(),
            files: Vec::new(),
            provided_by_system: false,
            runs_in_cloud: true,
            named_paths: Vec::new(),
            engine_settings,
            supported_platforms: PlatformTarget::ALL.to_vec(),
            supported_languages: Vec::new(),
        };
        descriptor.validate()?;
        llm_cloud::parse_model_spec(&descriptor)?;
        Ok(descriptor)
    }
}

/// Converts valid custom models into runtime descriptors, logging and skipping malformed entries.
pub(super) fn descriptors_for(
    entries: &[SavedCustomLlm],
    presets: &[LlmPresetConfig],
) -> Vec<ModelDescriptor> {
    entries
        .iter()
        .filter_map(|entry| match entry.to_descriptor(presets) {
            Ok(descriptor) => Some(descriptor),
            Err(error) => {
                log::warn!(
                    "Ignoring invalid custom language model '{}' (kind={}): {error}",
                    entry.id,
                    error.kind.code()
                );
                None
            }
        })
        .collect()
}

pub(super) fn all_capability_names() -> Vec<String> {
    LlmCapability::ALL
        .iter()
        .map(|cap| cap.as_str().to_owned())
        .collect()
}

pub(super) fn validate_model_id(raw: &str) -> AppResult<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed != raw
        || trimmed.starts_with('.')
        || trimmed.ends_with('.')
        || !trimmed
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_'))
    {
        return Err(AppError::validation(format!(
            "custom language model id '{raw}' is not valid"
        )));
    }
    Ok(trimmed.to_owned())
}

pub(super) fn validate_plain_required(field: &str, raw: &str) -> AppResult<String> {
    if raw.chars().any(char::is_control) {
        return Err(AppError::validation(format!(
            "{field} must not contain control characters"
        )));
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppError::validation(format!("{field} must not be empty")));
    }
    Ok(trimmed.to_owned())
}

pub(super) fn normalize_optional_name(raw_name: &str) -> AppResult<Option<String>> {
    if raw_name.chars().any(char::is_control) {
        return Err(AppError::validation(
            "name must not contain control characters",
        ));
    }
    let trimmed = raw_name.trim();
    if trimmed.is_empty() {
        Ok(None)
    } else {
        Ok(Some(trimmed.to_owned()))
    }
}

pub(super) fn validate_secret_key_name(raw: &str) -> AppResult<String> {
    if raw.trim().is_empty()
        || raw != raw.trim()
        || raw.contains('\0')
        || raw.chars().any(char::is_control)
    {
        return Err(AppError::validation(
            "secretKey must be a non-empty plain key without surrounding whitespace",
        ));
    }
    Ok(raw.to_owned())
}

pub(super) fn parse_capabilities(raw: &[String]) -> AppResult<Vec<LlmCapability>> {
    let mut parsed = Vec::with_capacity(raw.len());
    for item in raw {
        let cap: LlmCapability = item.parse()?;
        if !parsed.contains(&cap) {
            parsed.push(cap);
        }
    }
    if parsed.is_empty() {
        return Err(AppError::validation(
            "custom language model must declare at least one capability",
        ));
    }
    Ok(parsed)
}
