//! Commands that save, remove, and check presence of cloud model API credentials without
//! ever returning secret values to the page.

use dictation_api::SecretStore;
use dictation_types::{AppError, AppResult, ModelId, ProviderId, SecretString};
use model_store::ModelCatalog;
use tauri::AppHandle;

use super::problem::{Problem, problem};
use super::saved::{SavedCloudAsr, SavedDictation};
use super::{load_for_dictation, state};

const SECRET_KEY: &str = "secretKey";

fn validate_secret_key<'a>(catalog: &ModelCatalog, key: &'a str) -> AppResult<&'a str> {
    if key.trim().is_empty() || key != key.trim() {
        return Err(AppError::validation(
            "secret key must be a non-empty key without surrounding whitespace",
        ));
    }
    let known_model = catalog.entries().iter().any(|entry| {
        entry.runs_in_cloud && entry.engine_setting(SECRET_KEY).is_some_and(|k| k == key)
    });
    let known_provider = catalog
        .cloud_asr_providers()
        .iter()
        .any(|provider| provider.all_secret_keys().contains(&key));
    if !known_model && !known_provider {
        return Err(AppError::not_found(format!(
            "secret key '{key}' is not declared by any cloud provider or model in the catalog"
        )));
    }
    Ok(key)
}

pub(crate) fn save_secret(
    catalog: &ModelCatalog,
    store: &dyn SecretStore,
    key: &str,
    secret: String,
) -> AppResult<()> {
    let key = validate_secret_key(catalog, key)?;
    let secret = SecretString::try_new(secret.trim())?;
    store.set_secret(key, secret)
}

pub(crate) fn remove_secret(
    catalog: &ModelCatalog,
    store: &dyn SecretStore,
    key: &str,
) -> AppResult<bool> {
    let key = validate_secret_key(catalog, key)?;
    store.delete_secret(key)
}

pub(crate) fn check_secret(
    catalog: &ModelCatalog,
    store: &dyn SecretStore,
    key: &str,
) -> AppResult<bool> {
    let key = validate_secret_key(catalog, key)?;
    store.has_secret(key)
}

fn cloud_uses_secret_key(catalog: &ModelCatalog, cloud: &SavedCloudAsr, key: &str) -> bool {
    let Some(provider) = catalog.cloud_asr_provider(&ProviderId::new(cloud.provider.trim())) else {
        return false;
    };
    let matched_region = cloud
        .region
        .as_deref()
        .and_then(|id| provider.region(id))
        .map(|entry| entry.id.as_str())
        .or_else(|| {
            cloud
                .endpoint
                .as_deref()
                .and_then(|url| provider.region_for_endpoint(url))
                .map(|entry| entry.id.as_str())
        });
    provider.secret_key_for_region(matched_region) == key
}

fn saved_uses_secret_key(catalog: &ModelCatalog, saved: &SavedDictation, key: &str) -> bool {
    if let Some(cloud_asr) = &saved.cloud_asr
        && cloud_uses_secret_key(catalog, cloud_asr, key)
    {
        return true;
    }
    if saved.fallbacks.iter().any(|entry| {
        entry
            .as_cloud()
            .is_some_and(|cloud| cloud_uses_secret_key(catalog, &cloud, key))
    }) {
        return true;
    }
    let ids = saved
        .llm_model
        .iter()
        .chain(saved.translation_llm_model.iter())
        .chain(saved.ask_llm_model.iter())
        .map(|raw| raw.trim())
        .filter(|raw| !raw.is_empty());
    ids.into_iter().any(|id| {
        catalog.get(&ModelId::new(id)).is_some_and(|entry| {
            entry.runs_in_cloud && entry.engine_setting(SECRET_KEY) == Some(key)
        })
    })
}

fn reapply_if_referenced<F>(
    catalog: &ModelCatalog,
    saved: Option<&SavedDictation>,
    key: &str,
    apply: F,
) -> AppResult<()>
where
    F: FnOnce(&SavedDictation) -> AppResult<()>,
{
    if let Some(saved) = saved
        && saved_uses_secret_key(catalog, saved, key)
    {
        apply(saved)?;
    }
    Ok(())
}

pub(crate) fn save_secret_and_reapply<F>(
    catalog: &ModelCatalog,
    store: &dyn SecretStore,
    key: &str,
    secret: String,
    saved: Option<&SavedDictation>,
    apply: F,
) -> AppResult<()>
where
    F: FnOnce(&SavedDictation) -> AppResult<()>,
{
    save_secret(catalog, store, key, secret)?;
    reapply_if_referenced(catalog, saved, key, apply)
}

pub(crate) fn remove_secret_and_reapply<F>(
    catalog: &ModelCatalog,
    store: &dyn SecretStore,
    key: &str,
    saved: Option<&SavedDictation>,
    apply: F,
) -> AppResult<bool>
where
    F: FnOnce(&SavedDictation) -> AppResult<()>,
{
    let removed = remove_secret(catalog, store, key)?;
    reapply_if_referenced(catalog, saved, key, apply)?;
    Ok(removed)
}

/// Saves a cloud credential in the platform secret store.
#[tauri::command]
pub(crate) fn set_cloud_secret(app: AppHandle, key: String, secret: String) -> Result<(), Problem> {
    let dictation = state(&app)?;
    let saved = load_for_dictation(&app, &dictation);
    save_secret_and_reapply(
        &dictation.catalog,
        &*dictation.secrets,
        &key,
        secret,
        saved.as_ref(),
        |saved| dictation.apply(saved),
    )
    .map_err(problem)
}

/// Removes a cloud credential from the platform secret store, returning whether one existed.
#[tauri::command]
pub(crate) fn delete_cloud_secret(app: AppHandle, key: String) -> Result<bool, Problem> {
    let dictation = state(&app)?;
    let saved = load_for_dictation(&app, &dictation);
    remove_secret_and_reapply(
        &dictation.catalog,
        &*dictation.secrets,
        &key,
        saved.as_ref(),
        |saved| dictation.apply(saved),
    )
    .map_err(problem)
}

/// Reports whether a non-empty credential is stored for `key`, without exposing its value.
#[tauri::command]
pub(crate) fn has_cloud_secret(app: AppHandle, key: String) -> Result<bool, Problem> {
    let dictation = state(&app)?;
    check_secret(&dictation.catalog, &*dictation.secrets, &key).map_err(problem)
}

#[cfg(test)]
#[path = "secrets_tests.rs"]
mod tests;
