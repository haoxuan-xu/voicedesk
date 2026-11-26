//! Lists catalog and custom language models, manages custom endpoints, and provides read-only
//! language-pair checks for macOS System Translation without ever returning stored secrets.

use dictation_types::{Language, LlmCapability, ModelInstallState};
use llm_cloud::{is_loopback_endpoint, model_facts::SECRET_KEY};
use llm_local::{LanguagePairStatus, LanguagePairStatusItem};
use model_store::current_platform;
use runtime::{
    LlmAvailability, LlmModelAvailability, LlmUnavailableKind, check_llm_model,
    check_system_translation_pairs as query_pairs, list_llm_availability,
};
use serde::Serialize;

pub(crate) use super::custom_llm::ProbeSlot;
use super::custom_llm::{SaveCustomLlmInput, SavedCustomLlm, delete_custom_llm, upsert_custom_llm};
use super::problem::llm_unavailable_reason;
use super::saved_hotkeys::TauriSettingsStore;
use super::*;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LlmModelView {
    id: String,
    name: String,
    custom_name: Option<String>,
    engine: String,
    provided_by_system: bool,
    runs_in_cloud: bool,
    custom: bool,
    preset_id: Option<String>,
    endpoint: Option<String>,
    remote_model: Option<String>,
    secret_key: Option<String>,
    has_secret: bool,
    is_local_service: bool,
    size_bytes: u64,
    files: Vec<String>,
    /// `notInstalled`, `downloading`, `paused`, `installed`, `needsSecret` or `corrupted`.
    state: &'static str,
    downloaded_bytes: u64,
    license: Option<String>,
    capabilities: Vec<&'static str>,
    recommended_for: Vec<&'static str>,
    available: bool,
    unavailable_reason: Option<&'static str>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LlmPresetView {
    id: String,
    name: String,
    endpoint: String,
    recommended_model: String,
    is_local_service: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SystemTranslationPairView {
    source_language: String,
    target_language: String,
    /// `installed`, `notInstalled`, `sameLanguage`, or `unsupported`.
    status: &'static str,
}

impl From<LanguagePairStatusItem> for SystemTranslationPairView {
    fn from(item: LanguagePairStatusItem) -> Self {
        Self {
            source_language: item.source_language,
            target_language: item.target_language,
            status: match item.status {
                LanguagePairStatus::Installed => "installed",
                LanguagePairStatus::NotInstalled => "notInstalled",
                LanguagePairStatus::SameLanguage => "sameLanguage",
                LanguagePairStatus::Unsupported => "unsupported",
            },
        }
    }
}

impl LlmPresetView {
    fn from_config(preset: &crate::LlmPresetConfig) -> Self {
        Self {
            id: preset.id.clone(),
            name: preset.name.clone(),
            endpoint: preset.endpoint.clone(),
            recommended_model: preset.recommended_model.clone(),
            is_local_service: is_loopback_endpoint(&preset.endpoint),
        }
    }
}

impl LlmModelView {
    pub(crate) fn from_availability(
        item: &LlmModelAvailability,
        install_state: Option<&ModelInstallState>,
    ) -> Self {
        let model = &item.descriptor;
        let secret_key = model
            .runs_in_cloud
            .then(|| model.engine_setting(SECRET_KEY).map(ToOwned::to_owned))
            .flatten();
        let (available, unavailable_reason) = availability_fields(model, &item.availability);
        let (state, downloaded_bytes) = match install_state {
            Some(ModelInstallState::NotInstalled) => ("notInstalled", 0),
            Some(ModelInstallState::Downloading {
                downloaded_bytes, ..
            }) => ("downloading", *downloaded_bytes),
            Some(ModelInstallState::Paused {
                downloaded_bytes, ..
            }) => ("paused", *downloaded_bytes),
            Some(ModelInstallState::Installed { .. }) => ("installed", model.size_bytes()),
            Some(ModelInstallState::NeedsSecret) => ("needsSecret", 0),
            Some(ModelInstallState::Corrupted { .. }) => ("corrupted", 0),
            None if model.provided_by_system => ("installed", 0),
            None if model.runs_in_cloud => {
                if available {
                    ("installed", 0)
                } else {
                    ("needsSecret", 0)
                }
            }
            None if available => ("installed", model.size_bytes()),
            None => ("notInstalled", 0),
        };
        let has_secret = model.runs_in_cloud && secret_key.is_some() && available;
        Self {
            id: model.id.as_str().to_owned(),
            name: model.name.clone(),
            custom_name: None,
            engine: model.engine.as_str().to_owned(),
            provided_by_system: model.provided_by_system,
            runs_in_cloud: model.runs_in_cloud,
            custom: false,
            preset_id: None,
            endpoint: None,
            remote_model: None,
            secret_key,
            has_secret,
            is_local_service: false,
            size_bytes: model.size_bytes(),
            files: model.files.iter().map(|file| file.path.clone()).collect(),
            state,
            downloaded_bytes,
            license: model.license.clone(),
            capabilities: model
                .capabilities
                .iter()
                .map(LlmCapability::as_str)
                .collect(),
            recommended_for: model
                .recommended_for
                .iter()
                .map(LlmCapability::as_str)
                .collect(),
            available,
            unavailable_reason,
        }
    }

    pub(crate) fn from_custom(
        saved: &SavedCustomLlm,
        descriptor: &dictation_types::ModelDescriptor,
        availability: &LlmAvailability,
    ) -> Self {
        let (available, unavailable_reason) = availability_fields(descriptor, availability);
        let has_secret = saved.secret_key.is_some() && available;
        let state = if available {
            "installed"
        } else if unavailable_reason == Some("secretMissing") {
            "needsSecret"
        } else {
            "corrupted"
        };
        Self {
            id: descriptor.id.as_str().to_owned(),
            name: saved.effective_name(),
            custom_name: saved.name.clone(),
            engine: descriptor.engine.as_str().to_owned(),
            provided_by_system: false,
            runs_in_cloud: true,
            custom: true,
            preset_id: saved.preset_id.clone(),
            endpoint: Some(saved.endpoint.clone()),
            remote_model: Some(saved.remote_model.clone()),
            secret_key: saved.secret_key.clone(),
            has_secret,
            is_local_service: is_loopback_endpoint(&saved.endpoint),
            size_bytes: 0,
            files: Vec::new(),
            state,
            downloaded_bytes: 0,
            license: None,
            capabilities: descriptor
                .capabilities
                .iter()
                .map(LlmCapability::as_str)
                .collect(),
            recommended_for: Vec::new(),
            available,
            unavailable_reason,
        }
    }
}

/// Catalog entries that are simply not installed, unsupported by this machine, disabled in system
/// settings, or missing a cloud key are routine states when opening Settings rather than runtime
/// anomalies, so they stay at debug level instead of flooding the warning log on every refresh.
fn is_expected_unavailability(kind: LlmUnavailableKind) -> bool {
    matches!(
        kind,
        LlmUnavailableKind::ModelNotReady
            | LlmUnavailableKind::UnsupportedHardware
            | LlmUnavailableKind::UnsupportedOsVersion
            | LlmUnavailableKind::SystemTranslationUnsupportedOsVersion
            | LlmUnavailableKind::FeatureDisabled
            | LlmUnavailableKind::SecretMissing
    )
}

fn availability_fields(
    model: &dictation_types::ModelDescriptor,
    availability: &LlmAvailability,
) -> (bool, Option<&'static str>) {
    match availability {
        LlmAvailability::Available => (true, None),
        LlmAvailability::Unavailable { kind, detail } => {
            let detail_text = detail.as_deref().unwrap_or("no detail");
            if is_expected_unavailability(*kind) {
                log::debug!(
                    "Language model {} is unavailable ({kind:?}): {detail_text}",
                    model.id
                );
            } else {
                log::warn!(
                    "Language model {} is unavailable ({kind:?}): {detail_text}",
                    model.id
                );
            }
            (false, Some(llm_unavailable_reason(*kind)))
        }
    }
}

#[tauri::command]
pub(crate) fn list_llm_presets() -> Vec<LlmPresetView> {
    crate::app_config()
        .llm_presets
        .iter()
        .map(LlmPresetView::from_config)
        .collect()
}

#[tauri::command]
pub(crate) async fn list_llm_models(app: AppHandle) -> Result<Vec<LlmModelView>, Problem> {
    let (catalog, helpers, config, models, secrets, presets, custom_entries) = {
        let dictation = state(&app)?;
        (
            dictation.catalog.clone(),
            dictation.llm_helpers.clone(),
            dictation.llm_config.clone(),
            Arc::clone(&dictation.models) as Arc<dyn ModelStore>,
            Arc::clone(&dictation.secrets),
            dictation.llm_presets.clone(),
            dictation.custom_llms_snapshot(),
        )
    };
    let views = tauri::async_runtime::spawn_blocking(move || {
        let items = list_llm_availability(
            &catalog,
            current_platform(),
            &helpers,
            &config,
            Some(&models),
            Some(&secrets),
        );
        let mut views: Vec<LlmModelView> = items
            .iter()
            .map(|item| {
                let status = models.get_status(&item.descriptor.id).ok().flatten();
                LlmModelView::from_availability(item, status.as_ref().map(|s| &s.state))
            })
            .collect();
        for saved in &custom_entries {
            let descriptor = match saved.to_descriptor(&presets) {
                Ok(descriptor) => descriptor,
                Err(error) => {
                    log::warn!(
                        "Skipping invalid custom language model '{}' (kind={}): {error}",
                        saved.id,
                        error.kind.code()
                    );
                    continue;
                }
            };
            let availability = check_llm_model(
                &descriptor,
                &helpers,
                &config,
                Some(&models),
                Some(&secrets),
            );
            views.push(LlmModelView::from_custom(saved, &descriptor, &availability));
        }
        views
    })
    .await
    .map_err(internal)?;
    Ok(views)
}

#[tauri::command]
pub(crate) async fn save_custom_llm_model(
    app: AppHandle,
    input: SaveCustomLlmInput,
) -> Result<LlmModelView, Problem> {
    let worker = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let dictation = state(&worker)?;
        let store = worker.store(crate::SETTINGS).map_err(storage)?;
        let adapter = TauriSettingsStore(store);

        let (saved, descriptor) = {
            let mut entries = dictation
                .custom_llms
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            upsert_custom_llm(
                &adapter,
                &dictation.llm_presets,
                &dictation.catalog,
                &*dictation.secrets,
                &mut entries,
                input,
            )
            .map_err(problem)?
        };

        if let Some(saved_dictation) = load_for_dictation(&worker, &dictation)
            && let Err(error) = dictation.apply(&saved_dictation)
        {
            log::warn!(
                "Could not reapply settings after saving custom language model '{}' (kind={}): {error}",
                saved.id,
                error.kind.code()
            );
        }

        let models = Arc::clone(&dictation.models) as Arc<dyn ModelStore>;
        let availability = check_llm_model(
            &descriptor,
            &dictation.llm_helpers,
            &dictation.llm_config,
            Some(&models),
            Some(&dictation.secrets),
        );
        Ok(LlmModelView::from_custom(
            &saved,
            &descriptor,
            &availability,
        ))
    })
    .await
    .map_err(internal)?
}

#[tauri::command]
pub(crate) async fn delete_custom_llm_model(app: AppHandle, id: String) -> Result<bool, Problem> {
    let worker = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let dictation = state(&worker)?;
        let store = worker.store(crate::SETTINGS).map_err(storage)?;
        let adapter = TauriSettingsStore(store);

        let removed = {
            let mut entries = dictation
                .custom_llms
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            delete_custom_llm(
                &adapter,
                &dictation.catalog,
                &*dictation.secrets,
                &mut entries,
                &id,
                |model_id| dictation.runtime.unload_llm(model_id),
            )
            .map_err(problem)?
        };

        if removed
            && let Some(saved_dictation) = load_for_dictation(&worker, &dictation)
            && let Err(error) = dictation.apply(&saved_dictation)
        {
            log::warn!(
                "Could not reapply settings after deleting custom language model '{id}' (kind={}): {error}",
                error.kind.code()
            );
        }

        Ok(removed)
    })
    .await
    .map_err(internal)?
}

/// Read-only check of macOS System Translation offline language packs for the caller's dictation
/// languages and target language. Never triggers a download or system prompt.
#[tauri::command]
pub(crate) async fn check_system_translation_pairs(
    app: AppHandle,
    source_languages: Vec<String>,
    target_language: String,
) -> Result<Vec<SystemTranslationPairView>, Problem> {
    let parsed_sources = source_languages
        .iter()
        .map(|raw| Language::parse(raw))
        .collect::<AppResult<Vec<_>>>()
        .map_err(problem)?;
    let parsed_target = Language::parse(&target_language).map_err(problem)?;
    let (helpers, config) = {
        let dictation = state(&app)?;
        (dictation.llm_helpers.clone(), dictation.llm_config.clone())
    };
    let items = tauri::async_runtime::spawn_blocking(move || {
        query_pairs(&helpers, &config, &parsed_sources, &parsed_target)
    })
    .await
    .map_err(internal)?
    .map_err(problem)?;
    Ok(items
        .into_iter()
        .map(SystemTranslationPairView::from)
        .collect())
}

#[cfg(test)]
#[path = "llm_tests.rs"]
mod tests;
