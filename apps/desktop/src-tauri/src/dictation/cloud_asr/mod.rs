//! Cloud speech recognition provider views, validation, credential storage, and Tauri commands.

pub(in crate::dictation) mod migration;
#[cfg(test)]
mod migration_tests;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use dictation_api::SecretStore;
use dictation_types::{
    AppError, AppResult, AsrEngineKind, CloudAsrProviderDescriptor, PlatformTarget, ProviderId,
    SecretString,
};
use model_store::{ModelCatalog, current_platform};
use serde::{Deserialize, Serialize};
use tauri::AppHandle;
use tauri_plugin_store::StoreExt;

use crate::dictation::problem::{Problem, problem, storage};
use crate::dictation::saved::{
    SavedCloudAsr, SavedCloudAsrProviderConfig, SavedDictation, SavedFallback,
};
use crate::dictation::saved_apply::fallback_identity;
use crate::dictation::saved_hotkeys::save_to_tauri;
use crate::dictation::views::LanguageMixingView;
use crate::dictation::{SAVED_KEY, load_for_dictation, state};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CloudAsrRegionView {
    pub id: String,
    pub name: String,
    pub localized_names: BTreeMap<String, String>,
    pub endpoint: String,
    pub secret_key: String,
    pub has_secret: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CloudAsrProviderView {
    pub id: String,
    pub name: String,
    pub protocol: String,
    pub secret_key: String,
    pub has_secret: bool,
    pub default_endpoint: Option<String>,
    pub regions: Vec<CloudAsrRegionView>,
    pub preset_models: Vec<String>,
    pub languages: Vec<String>,
    pub language_mixing: Option<LanguageMixingView>,
    pub supports_hotwords: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SaveCloudAsrProviderInput {
    pub provider: String,
    pub model: String,
    #[serde(default)]
    pub region: Option<String>,
    #[serde(default)]
    pub endpoint: Option<String>,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub clear_api_key: bool,
    #[serde(default)]
    pub activate_as_cloud_model: bool,
    #[serde(default)]
    pub activate_as_primary_engine: bool,
}

pub(crate) fn provider_view(
    provider: &CloudAsrProviderDescriptor,
    secrets: &dyn SecretStore,
) -> CloudAsrProviderView {
    let has_secret = secrets.has_secret(&provider.secret_key).unwrap_or(false);
    let caps = asr_cloud::provider_capabilities_of(provider).ok();
    let language_mixing = caps
        .as_ref()
        .map(|caps| LanguageMixingView::from(&caps.language_mixing));
    let supports_hotwords = caps.as_ref().is_some_and(|caps| caps.supports_hotwords);
    let regions = provider
        .regions
        .iter()
        .map(|region| {
            let effective_key = region.secret_key.as_deref().unwrap_or(&provider.secret_key);
            let region_has_secret = secrets.has_secret(effective_key).unwrap_or(false);
            CloudAsrRegionView {
                id: region.id.clone(),
                name: region.name.clone(),
                localized_names: region.localized_names.iter().cloned().collect(),
                endpoint: region.endpoint.clone(),
                secret_key: effective_key.to_owned(),
                has_secret: region_has_secret,
            }
        })
        .collect();
    CloudAsrProviderView {
        id: provider.id.as_str().to_owned(),
        name: provider.name.clone(),
        protocol: provider.protocol.clone(),
        secret_key: provider.secret_key.clone(),
        has_secret,
        default_endpoint: provider.endpoint.clone(),
        regions,
        preset_models: provider.preset_models.clone(),
        languages: provider
            .supported_languages
            .iter()
            .map(|language| language.code())
            .collect(),
        language_mixing,
        supports_hotwords,
    }
}

pub(crate) fn list_provider_views(
    catalog: &ModelCatalog,
    secrets: &dyn SecretStore,
    platform: Option<PlatformTarget>,
) -> Vec<CloudAsrProviderView> {
    let providers: Vec<&CloudAsrProviderDescriptor> = match platform {
        Some(target) => catalog.cloud_asr_providers_for_platform(target),
        None => catalog.cloud_asr_providers().iter().collect(),
    };
    providers
        .into_iter()
        .map(|provider| provider_view(provider, secrets))
        .collect()
}

pub(crate) struct SavedCloudProviderResult {
    pub(crate) settings: SavedDictation,
    pub(crate) view: CloudAsrProviderView,
}

/// Validates and saves one cloud ASR provider's model/region/endpoint configuration and optional
/// API key, returning the updated settings (for persistence and runtime apply) and refreshed view.
pub(crate) fn save_provider_config(
    catalog: &ModelCatalog,
    secrets: &dyn SecretStore,
    mut saved: SavedDictation,
    input: SaveCloudAsrProviderInput,
) -> AppResult<SavedCloudProviderResult> {
    let provider_id = ProviderId::new(input.provider.trim());
    let provider = catalog.cloud_asr_provider(&provider_id).ok_or_else(|| {
        AppError::not_found(format!(
            "cloud recognition provider '{}' is not in the catalog",
            input.provider
        ))
    })?;

    let trimmed_key = input
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if input.clear_api_key && trimmed_key.is_some() {
        return Err(AppError::validation(
            "cannot supply a new API key and clear the API key at the same time",
        ));
    }

    let model_name = input.model.trim();
    if model_name.is_empty() || model_name.chars().any(char::is_control) {
        return Err(AppError::validation(
            "cloud recognition model name must be a non-empty plain string",
        ));
    }
    let region = input
        .region
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned);
    let endpoint_override = input
        .endpoint
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned);

    let descriptor = provider.to_model_descriptor(
        model_name,
        region.as_deref(),
        endpoint_override.as_deref(),
    )?;
    let spec = asr_cloud::parse_model_spec(&descriptor)?;

    let matched_region = region
        .as_deref()
        .and_then(|id| provider.region(id))
        .filter(|entry| entry.endpoint == spec.endpoint)
        .map(|entry| entry.id.clone())
        .or_else(|| {
            provider
                .region_for_endpoint(&spec.endpoint)
                .map(|entry| entry.id.clone())
        });
    let target_secret_key = provider.secret_key_for_region(matched_region.as_deref());

    let had_secret = secrets.has_secret(target_secret_key)?;
    if let Some(raw_secret) = trimmed_key {
        let secret = SecretString::try_new(raw_secret)?;
        secrets.set_secret(target_secret_key, secret)?;
    } else if input.clear_api_key {
        secrets.delete_secret(target_secret_key)?;
    } else if !had_secret {
        return Err(AppError::secret_missing(format!(
            "API key is required for cloud provider '{}'",
            provider.id
        )));
    }

    let provider_config = SavedCloudAsrProviderConfig {
        model: model_name.to_owned(),
        region: matched_region.clone(),
        endpoint: Some(spec.endpoint.clone()),
    };
    saved
        .cloud_asr_providers
        .insert(provider.id.as_str().to_owned(), provider_config);

    let is_current_provider = saved
        .cloud_asr
        .as_ref()
        .is_some_and(|current| current.provider == provider.id.as_str());
    let has_secret_now = !input.clear_api_key && (had_secret || trimmed_key.is_some());
    let should_select_cloud_model =
        is_current_provider || (has_secret_now && input.activate_as_cloud_model);
    if should_select_cloud_model {
        saved.cloud_asr = Some(SavedCloudAsr {
            provider: provider.id.as_str().to_owned(),
            model: model_name.to_owned(),
            region: matched_region,
            endpoint: Some(spec.endpoint),
        });
    }

    if has_secret_now && input.activate_as_primary_engine {
        saved.engine = Some(AsrEngineKind::Cloud.as_str().to_owned());
        let primary_id = saved
            .cloud_asr
            .as_ref()
            .and_then(SavedFallback::from_cloud)
            .and_then(|entry| fallback_identity(&entry, catalog));
        if let Some(primary_id) = primary_id {
            saved
                .fallbacks
                .retain(|entry| fallback_identity(entry, catalog).as_ref() != Some(&primary_id));
        }
    }

    let view = provider_view(provider, secrets);
    Ok(SavedCloudProviderResult {
        settings: saved,
        view,
    })
}

/// Lists all cloud ASR providers available on the current platform along with credential status.
#[tauri::command]
pub(crate) fn list_cloud_asr_providers(
    app: AppHandle,
) -> Result<Vec<CloudAsrProviderView>, Problem> {
    let dictation = state(&app)?;
    Ok(list_provider_views(
        &dictation.catalog,
        &*dictation.secrets,
        current_platform(),
    ))
}

/// Saves a cloud ASR provider's configuration (model, region/endpoint, and optional API key),
/// persists dictation settings, and reapplies the runtime.
#[tauri::command]
pub(crate) fn save_cloud_asr_provider(
    app: AppHandle,
    input: SaveCloudAsrProviderInput,
) -> Result<CloudAsrProviderView, Problem> {
    let dictation = state(&app)?;
    let saved = load_for_dictation(&app, &dictation).ok_or_else(|| {
        problem(AppError::validation(
            "choose recognition languages before configuring a cloud provider",
        ))
    })?;
    let outcome = save_provider_config(&dictation.catalog, &*dictation.secrets, saved, input)
        .map_err(problem)?;
    dictation.apply(&outcome.settings).map_err(problem)?;
    let store = app.store(crate::SETTINGS).map_err(storage)?;
    let platform = dictation.initial_hotkey_platform;
    save_to_tauri(store, SAVED_KEY, &outcome.settings, platform).map_err(problem)?;
    Ok(outcome.view)
}
