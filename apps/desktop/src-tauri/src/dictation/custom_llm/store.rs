//! Persistence, CRUD mutations, and one-time legacy credential migration for custom LLMs.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use dictation_api::SecretStore;
use dictation_types::{AppError, AppResult, ModelDescriptor, ModelId, SecretString};
use llm_cloud::normalize_chat_completions_endpoint;
use model_store::ModelCatalog;
use serde_json::Value;

use super::{
    CUSTOM_LLMS_KEY, LEGACY_CLOUD_LLM_MIGRATED_KEY, SaveCustomLlmInput, SavedCustomLlm,
    all_capability_names, normalize_optional_name, parse_capabilities, validate_plain_required,
};
use crate::LlmPresetConfig;
use crate::dictation::saved_hotkeys::SettingsStore;

const CATALOG_SECRET_KEY: &str = "secretKey";

static ID_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// Loads saved custom language models and performs the one-time migration for users who previously
/// saved API keys under legacy bundled cloud LLM presets.
pub(in crate::dictation) fn load_and_migrate_custom_llms(
    store: &dyn SettingsStore,
    presets: &[LlmPresetConfig],
    catalog: &ModelCatalog,
    secrets: &dyn SecretStore,
) -> Vec<SavedCustomLlm> {
    let mut entries = load_stored_entries(store);
    if store.get(LEGACY_CLOUD_LLM_MIGRATED_KEY) == Some(Value::Bool(true)) {
        return entries;
    }

    let mut migrated_any = false;
    let mut had_secret_error = false;
    for preset in presets {
        let (Some(legacy_id), Some(legacy_key)) = (
            preset.legacy_model_id.as_deref(),
            preset.legacy_secret_key.as_deref(),
        ) else {
            continue;
        };
        if has_id_case_insensitive(&entries, legacy_id)
            || catalog_has_id_case_insensitive(catalog, legacy_id)
        {
            continue;
        }
        match secrets.has_secret(legacy_key) {
            Ok(true) => {
                let candidate = SavedCustomLlm {
                    id: legacy_id.to_owned(),
                    name: normalize_optional_name(&preset.name).ok().flatten(),
                    preset_id: Some(preset.id.clone()),
                    endpoint: preset.endpoint.clone(),
                    remote_model: preset.recommended_model.clone(),
                    secret_key: Some(legacy_key.to_owned()),
                    capabilities: all_capability_names(),
                };
                match candidate.to_descriptor(presets) {
                    Ok(_) => {
                        entries.push(candidate);
                        migrated_any = true;
                    }
                    Err(error) => {
                        log::warn!(
                            "Could not migrate legacy cloud language model '{legacy_id}' (kind={}): {error}",
                            error.kind.code()
                        );
                    }
                }
            }
            Ok(false) => {}
            Err(error) => {
                log::warn!(
                    "Could not check legacy cloud LLM credential '{legacy_key}' (kind={}): {error}",
                    error.kind.code()
                );
                had_secret_error = true;
            }
        }
    }

    if !had_secret_error {
        let mut persist_ok = true;
        if migrated_any {
            match serde_json::to_value(&entries) {
                Ok(value) => store.set(CUSTOM_LLMS_KEY, value),
                Err(error) => {
                    log::warn!("Could not serialize migrated custom language models: {error}");
                    persist_ok = false;
                }
            }
        }
        if persist_ok {
            store.set(LEGACY_CLOUD_LLM_MIGRATED_KEY, Value::Bool(true));
            if let Err(error) = store.save() {
                log::warn!(
                    "Could not persist legacy cloud LLM migration state (kind={}): {error}",
                    error.kind.code()
                );
            }
        }
    }

    entries
}

/// Creates or updates a custom language model, writing or clearing its optional credential in the
/// OS `SecretStore` and persisting the secret-free configuration to `store`.
pub(in crate::dictation) fn upsert_custom_llm(
    store: &dyn SettingsStore,
    presets: &[LlmPresetConfig],
    catalog: &ModelCatalog,
    secrets: &dyn SecretStore,
    entries: &mut Vec<SavedCustomLlm>,
    input: SaveCustomLlmInput,
) -> AppResult<(SavedCustomLlm, ModelDescriptor)> {
    let remote_model = validate_plain_required("remoteModel", &input.remote_model)?;
    let endpoint_trimmed = validate_plain_required("endpoint", &input.endpoint)?;
    normalize_chat_completions_endpoint(&endpoint_trimmed)?;
    let custom_name = normalize_optional_name(&input.name)?;
    let capabilities = parse_capabilities(&input.capabilities)?;
    let capability_names: Vec<String> = capabilities
        .iter()
        .map(|cap| cap.as_str().to_owned())
        .collect();
    let preset_id = input
        .preset_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| validate_plain_required("presetId", value))
        .transpose()?;

    let new_secret = input
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if input.clear_api_key && new_secret.is_some() {
        return Err(AppError::validation(
            "cannot supply a new API key and clear the API key at the same time",
        ));
    }
    let validated_secret = new_secret.map(SecretString::try_new).transpose()?;

    let existing_index = match input
        .id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(target_id) => Some(
            entries
                .iter()
                .position(|entry| entry.id == target_id)
                .ok_or_else(|| {
                    AppError::not_found(format!(
                        "custom language model '{target_id}' was not found"
                    ))
                })?,
        ),
        None => None,
    };

    let id = match existing_index {
        Some(index) => entries[index].id.clone(),
        None => generate_custom_id(catalog, entries),
    };
    let old_secret_key = existing_index.and_then(|index| entries[index].secret_key.clone());

    let mut created_new_secret_key: Option<String> = None;
    let mut secret_key_to_delete: Option<String> = None;
    let next_secret_key = if let Some(secret) = validated_secret {
        let key = old_secret_key
            .clone()
            .unwrap_or_else(|| secret_key_for_id(&id));
        secrets.set_secret(&key, secret)?;
        if old_secret_key.is_none() {
            created_new_secret_key = Some(key.clone());
        }
        Some(key)
    } else if input.clear_api_key {
        if let Some(old_key) = old_secret_key
            && !is_secret_key_shared(entries, existing_index, catalog, &old_key)
        {
            secret_key_to_delete = Some(old_key);
        }
        None
    } else {
        old_secret_key
    };

    let saved = SavedCustomLlm {
        id,
        name: custom_name,
        preset_id,
        endpoint: endpoint_trimmed,
        remote_model,
        secret_key: next_secret_key,
        capabilities: capability_names,
    };
    let descriptor = match saved.to_descriptor(presets) {
        Ok(descriptor) => descriptor,
        Err(error) => {
            if let Some(new_key) = created_new_secret_key {
                let _ = secrets.delete_secret(&new_key);
            }
            return Err(error);
        }
    };

    let mut next_entries = entries.clone();
    match existing_index {
        Some(index) => next_entries[index] = saved.clone(),
        None => next_entries.push(saved.clone()),
    }

    if let Some(old_key) = secret_key_to_delete {
        secrets.delete_secret(&old_key)?;
    }

    if let Err(error) = persist_entries(store, &next_entries) {
        if let Some(new_key) = created_new_secret_key {
            let _ = secrets.delete_secret(&new_key);
        }
        return Err(error);
    }

    *entries = next_entries;
    Ok((saved, descriptor))
}

/// Deletes a custom language model, unloading any active runtime connection first and removing
/// its keychain credential when no other entry shares that secret key.
pub(in crate::dictation) fn delete_custom_llm<F>(
    store: &dyn SettingsStore,
    catalog: &ModelCatalog,
    secrets: &dyn SecretStore,
    entries: &mut Vec<SavedCustomLlm>,
    id: &str,
    unload: F,
) -> AppResult<bool>
where
    F: FnOnce(&ModelId),
{
    let target_id = id.trim();
    let Some(index) = entries.iter().position(|entry| entry.id == target_id) else {
        return Ok(false);
    };
    let removed = entries[index].clone();
    unload(&ModelId::new(&removed.id));

    let mut next_entries = entries.clone();
    next_entries.remove(index);

    if let Some(secret_key) = removed.secret_key.as_deref()
        && !is_secret_key_shared(entries, Some(index), catalog, secret_key)
    {
        secrets.delete_secret(secret_key)?;
    }

    persist_entries(store, &next_entries)?;
    *entries = next_entries;
    Ok(true)
}

fn load_stored_entries(store: &dyn SettingsStore) -> Vec<SavedCustomLlm> {
    let Some(raw) = store.get(CUSTOM_LLMS_KEY) else {
        return Vec::new();
    };
    let Some(items) = raw.as_array() else {
        log::warn!("Ignoring malformed '{CUSTOM_LLMS_KEY}' entry in settings store");
        return Vec::new();
    };
    let mut entries = Vec::with_capacity(items.len());
    for item in items {
        match serde_json::from_value::<SavedCustomLlm>(item.clone()) {
            Ok(entry) => {
                if has_id_case_insensitive(&entries, &entry.id) {
                    log::warn!("Ignoring duplicate custom language model '{}'", entry.id);
                    continue;
                }
                entries.push(entry);
            }
            Err(error) => {
                log::warn!("Ignoring malformed custom language model entry: {error}");
            }
        }
    }
    entries
}

fn persist_entries(store: &dyn SettingsStore, entries: &[SavedCustomLlm]) -> AppResult<()> {
    let value = serde_json::to_value(entries).map_err(|error| {
        AppError::storage(format!(
            "could not serialize custom language models: {error}"
        ))
    })?;
    store.set(CUSTOM_LLMS_KEY, value);
    store.save()
}

fn secret_key_for_id(id: &str) -> String {
    format!("custom_llm.{id}.api_key")
}

fn is_secret_key_shared(
    entries: &[SavedCustomLlm],
    skip_index: Option<usize>,
    catalog: &ModelCatalog,
    secret_key: &str,
) -> bool {
    let used_by_other_custom = entries
        .iter()
        .enumerate()
        .filter(|(index, _)| Some(*index) != skip_index)
        .any(|(_, entry)| entry.secret_key.as_deref() == Some(secret_key));
    if used_by_other_custom {
        return true;
    }
    catalog.entries().iter().any(|entry| {
        entry.runs_in_cloud && entry.engine_setting(CATALOG_SECRET_KEY) == Some(secret_key)
    })
}

fn generate_custom_id(catalog: &ModelCatalog, entries: &[SavedCustomLlm]) -> String {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0);
    loop {
        let seq = ID_SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let candidate = format!("custom-llm-{millis}-{seq}");
        if !has_id_case_insensitive(entries, &candidate)
            && !catalog_has_id_case_insensitive(catalog, &candidate)
        {
            return candidate;
        }
    }
}

fn has_id_case_insensitive(entries: &[SavedCustomLlm], target: &str) -> bool {
    entries
        .iter()
        .any(|entry| entry.id.eq_ignore_ascii_case(target))
}

fn catalog_has_id_case_insensitive(catalog: &ModelCatalog, target: &str) -> bool {
    catalog
        .entries()
        .iter()
        .any(|entry| entry.id.as_str().eq_ignore_ascii_case(target))
}
