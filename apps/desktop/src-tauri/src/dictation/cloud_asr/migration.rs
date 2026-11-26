//! One-time migrations from model-scoped cloud ASR credentials and model-ordered dictation
//! settings to provider/region credentials and engine-ordered settings.

use std::collections::BTreeMap;

use dictation_api::SecretStore;
use dictation_types::{AsrEngineKind, CloudAsrProviderDescriptor, ModelId, ModelKind, ProviderId};
use model_store::ModelCatalog;
use serde_json::Value;

use crate::dictation::saved::{
    SavedCloudAsr, SavedCloudAsrProviderConfig, SavedDictation, SavedFallback,
};
use crate::dictation::saved_apply::{
    FallbackIdentity, fallback_identity, normalize_saved_cloud_region, primary_fallback_identity,
};
use crate::dictation::saved_hotkeys::SettingsStore;

pub(crate) const LEGACY_CLOUD_ASR_SECRETS_MIGRATED_KEY: &str = "legacyCloudAsrSecretsMigrated";

/// Migrates historical model-scoped cloud ASR secrets to each target provider or region
/// `secretKey` and deletes each migrated legacy key only after its target key is confirmed in
/// `secrets`.
///
/// Regions declaring their own `secretKey` receive their own migrated credential so multi-region
/// accounts never overwrite or lose each other. Any secret-store error leaves legacy keys intact
/// and omits the completion flag so migration retries on the next startup.
pub(in crate::dictation) fn migrate_legacy_cloud_asr_secrets(
    store: &dyn SettingsStore,
    catalog: &ModelCatalog,
    secrets: &dyn SecretStore,
    saved_key: &str,
) {
    if store.get(LEGACY_CLOUD_ASR_SECRETS_MIGRATED_KEY) == Some(Value::Bool(true)) {
        return;
    }

    let preferred_legacy_ids = extract_legacy_model_ids(store.get(saved_key));
    let mut had_error = false;

    for provider in catalog.cloud_asr_providers() {
        let groups = grouped_legacy_keys_by_target(provider, &preferred_legacy_ids);
        for (target_key, legacy_keys) in groups {
            if !migrate_secret_group(secrets, &target_key, &legacy_keys) {
                had_error = true;
            }
        }
    }

    if !had_error {
        store.set(LEGACY_CLOUD_ASR_SECRETS_MIGRATED_KEY, Value::Bool(true));
        if let Err(error) = store.save() {
            log::warn!(
                "Could not persist legacy cloud ASR secret migration state (kind={}): {error}",
                error.kind.code()
            );
        }
    }
}

/// Migrates one target `secretKey` from its ordered legacy keys, returning `true` when every
/// secret store operation succeeded.
fn migrate_secret_group(
    secrets: &dyn SecretStore,
    target_key: &str,
    legacy_keys: &[String],
) -> bool {
    let current_secret = match secrets.get_secret(target_key) {
        Ok(secret) => secret.filter(|value| !value.is_empty()),
        Err(error) => {
            log::warn!(
                "Could not check cloud ASR secret '{target_key}' (kind={}): {error}",
                error.kind.code()
            );
            return false;
        }
    };

    let mut target_ready = current_secret.is_some();
    let mut keys_to_delete: Vec<&str> = Vec::new();

    for legacy_key in legacy_keys {
        match secrets.get_secret(legacy_key) {
            Ok(Some(secret)) if !secret.is_empty() => {
                if !target_ready {
                    match secrets.set_secret(target_key, secret) {
                        Ok(()) => {
                            target_ready = true;
                            keys_to_delete.push(legacy_key.as_str());
                        }
                        Err(error) => {
                            log::warn!(
                                "Could not migrate cloud ASR secret '{legacy_key}' to '{target_key}' (kind={}): {error}",
                                error.kind.code()
                            );
                            return false;
                        }
                    }
                } else {
                    keys_to_delete.push(legacy_key.as_str());
                }
            }
            Ok(Some(_)) => {
                keys_to_delete.push(legacy_key.as_str());
            }
            Ok(None) => {}
            Err(error) => {
                log::warn!(
                    "Could not read legacy cloud ASR secret '{legacy_key}' (kind={}): {error}",
                    error.kind.code()
                );
                return false;
            }
        }
    }

    let mut ok = true;
    for legacy_key in keys_to_delete {
        if let Err(error) = secrets.delete_secret(legacy_key) {
            log::warn!(
                "Could not remove migrated legacy cloud ASR secret '{legacy_key}' (kind={}): {error}",
                error.kind.code()
            );
            ok = false;
        }
    }
    ok
}

/// Converts legacy `model`, `fallbackModels`, and engine-only `fallbackEngines` fields into
/// `engine`, `localModel`, `cloudAsr`, `cloudAsrProviders`, and per-model `fallbacks`, then clears
/// all legacy fields. Returns `true` when any legacy field was present and cleared.
pub(in crate::dictation) fn migrate_legacy_asr_settings(
    saved: &mut SavedDictation,
    catalog: &ModelCatalog,
) -> bool {
    let legacy_primary = saved
        .model
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned);
    let legacy_fallbacks: Vec<String> = saved
        .fallback_models
        .iter()
        .map(|raw| raw.trim())
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned)
        .collect();
    let legacy_engines: Vec<String> = saved.fallback_engines.clone();

    let had_legacy = saved.model.is_some()
        || !saved.fallback_models.is_empty()
        || !saved.fallback_engines.is_empty();
    let mut normalized_cloud = false;
    if let Some(cloud) = saved.cloud_asr.as_mut()
        && normalize_saved_cloud_region(catalog, cloud)
    {
        normalized_cloud = true;
    }
    for entry in &mut saved.fallbacks {
        if let SavedFallback::Cloud {
            provider,
            model,
            region,
            endpoint,
        } = entry
        {
            let mut cloud = SavedCloudAsr {
                provider: provider.clone(),
                model: model.clone(),
                region: region.clone(),
                endpoint: endpoint.clone(),
            };
            if normalize_saved_cloud_region(catalog, &mut cloud) {
                *region = cloud.region;
                *endpoint = cloud.endpoint;
                normalized_cloud = true;
            }
        }
    }
    if !had_legacy {
        return normalized_cloud;
    }

    let primary_engine: Option<AsrEngineKind> = saved
        .engine
        .as_deref()
        .and_then(|raw| raw.parse::<AsrEngineKind>().ok());

    if primary_engine.is_none()
        && let Some(primary_id) = legacy_primary.as_deref()
        && let Some(target) = classify_legacy_model(
            catalog,
            primary_id,
            saved.cloud_asr.as_ref(),
            &saved.cloud_asr_providers,
        )
    {
        match target {
            LegacyTarget::System => {
                saved.engine = Some(AsrEngineKind::System.as_str().to_owned());
            }
            LegacyTarget::Local(model_id) => {
                saved.engine = Some(AsrEngineKind::Local.as_str().to_owned());
                if saved.local_model.is_none() {
                    saved.local_model = Some(model_id);
                }
            }
            LegacyTarget::Cloud(cloud) => {
                saved.engine = Some(AsrEngineKind::Cloud.as_str().to_owned());
                remember_cloud_provider(&mut saved.cloud_asr_providers, &cloud);
                if saved.cloud_asr.is_none() {
                    saved.cloud_asr = Some(cloud);
                }
            }
        }
    }

    let primary_identity = primary_fallback_identity(saved, catalog);
    let mut migrated: Vec<SavedFallback> = Vec::new();
    let mut seen: Vec<FallbackIdentity> = Vec::new();
    let mut push_unique = |entry: SavedFallback| {
        let Some(id) = fallback_identity(&entry, catalog) else {
            return;
        };
        if primary_identity.as_ref() == Some(&id) || seen.contains(&id) {
            return;
        }
        seen.push(id);
        migrated.push(entry);
    };

    for existing in saved.fallbacks.drain(..) {
        push_unique(existing);
    }

    for fallback_id in &legacy_fallbacks {
        let Some(target) = classify_legacy_model(
            catalog,
            fallback_id,
            saved.cloud_asr.as_ref(),
            &saved.cloud_asr_providers,
        ) else {
            log::warn!("Skipping unknown legacy fallback model '{fallback_id}' during migration");
            continue;
        };
        match target {
            LegacyTarget::System => push_unique(SavedFallback::System),
            LegacyTarget::Local(model_id) => {
                if saved.local_model.is_none() {
                    saved.local_model = Some(model_id.clone());
                }
                push_unique(SavedFallback::Local { model_id });
            }
            LegacyTarget::Cloud(cloud) => {
                remember_cloud_provider(&mut saved.cloud_asr_providers, &cloud);
                if saved.cloud_asr.is_none() {
                    saved.cloud_asr = Some(cloud.clone());
                }
                if let Some(entry) = SavedFallback::from_cloud(&cloud) {
                    push_unique(entry);
                }
            }
        }
    }

    for raw_engine in &legacy_engines {
        let trimmed = raw_engine.trim();
        if trimmed.is_empty() {
            continue;
        }
        let kind = match trimmed.parse::<AsrEngineKind>() {
            Ok(kind) => kind,
            Err(error) => {
                log::warn!(
                    "Skipping invalid legacy fallback engine '{trimmed}' during migration: {error}"
                );
                continue;
            }
        };
        match kind {
            AsrEngineKind::System => push_unique(SavedFallback::System),
            AsrEngineKind::Local => {
                if let Some(model_id) = saved
                    .local_model
                    .as_deref()
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(ToOwned::to_owned)
                {
                    push_unique(SavedFallback::Local { model_id });
                } else {
                    log::warn!(
                        "Skipping legacy 'local' fallback engine during migration because no localModel was configured"
                    );
                }
            }
            AsrEngineKind::Cloud => {
                if let Some(entry) = saved.cloud_asr.as_ref().and_then(SavedFallback::from_cloud) {
                    push_unique(entry);
                } else {
                    log::warn!(
                        "Skipping legacy 'cloud' fallback engine during migration because no cloudAsr was configured"
                    );
                }
            }
        }
    }

    saved.fallbacks = migrated;
    saved.model = None;
    saved.fallback_models.clear();
    saved.fallback_engines.clear();
    true
}

enum LegacyTarget {
    System,
    Local(String),
    Cloud(SavedCloudAsr),
}

fn classify_legacy_model(
    catalog: &ModelCatalog,
    raw_id: &str,
    saved_cloud: Option<&SavedCloudAsr>,
    saved_providers: &BTreeMap<String, SavedCloudAsrProviderConfig>,
) -> Option<LegacyTarget> {
    let trimmed = raw_id.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(descriptor) = catalog.get(&ModelId::new(trimmed))
        && descriptor.kind == ModelKind::Asr
    {
        if descriptor.provided_by_system {
            return Some(LegacyTarget::System);
        }
        if !descriptor.runs_in_cloud {
            return Some(LegacyTarget::Local(descriptor.id.as_str().to_owned()));
        }
    }
    if let Some((provider, legacy)) = catalog.find_legacy_cloud_asr(trimmed) {
        let endpoint = provider
            .resolve_endpoint(legacy.region.as_deref(), None)
            .ok();
        return Some(LegacyTarget::Cloud(SavedCloudAsr {
            provider: provider.id.as_str().to_owned(),
            model: legacy.remote_model.clone(),
            region: legacy.region.clone(),
            endpoint,
        }));
    }
    if let Some(rest) = trimmed.strip_prefix("cloud:")
        && let Some((provider_raw, model_part)) = rest.split_once(':')
        && let Some(provider) = catalog.cloud_asr_provider(&ProviderId::new(provider_raw.trim()))
    {
        if let Some((region_raw, remote_model)) = model_part.split_once(':')
            && let Some(region) = provider.region(region_raw.trim())
            && !remote_model.trim().is_empty()
        {
            return Some(LegacyTarget::Cloud(SavedCloudAsr {
                provider: provider.id.as_str().to_owned(),
                model: remote_model.trim().to_owned(),
                region: Some(region.id.clone()),
                endpoint: Some(region.endpoint.clone()),
            }));
        }

        let remote_model = model_part.trim();
        if remote_model.is_empty() {
            return None;
        }
        if let Some(default_endpoint) = &provider.endpoint {
            return Some(LegacyTarget::Cloud(SavedCloudAsr {
                provider: provider.id.as_str().to_owned(),
                model: remote_model.to_owned(),
                region: None,
                endpoint: Some(default_endpoint.clone()),
            }));
        }

        let remembered = saved_cloud
            .filter(|cloud| cloud.provider.trim() == provider.id.as_str())
            .map(|cloud| (cloud.region.as_deref(), cloud.endpoint.as_deref()))
            .or_else(|| {
                saved_providers
                    .get(provider.id.as_str())
                    .map(|cfg| (cfg.region.as_deref(), cfg.endpoint.as_deref()))
            });
        if let Some((region_hint, endpoint_hint)) = remembered
            && let Ok(endpoint) = provider.resolve_endpoint(region_hint, endpoint_hint)
        {
            let matched_region = region_hint
                .and_then(|id| provider.region(id))
                .filter(|entry| entry.endpoint == endpoint)
                .or_else(|| provider.region_for_endpoint(&endpoint))
                .map(|entry| entry.id.clone());
            return Some(LegacyTarget::Cloud(SavedCloudAsr {
                provider: provider.id.as_str().to_owned(),
                model: remote_model.to_owned(),
                region: matched_region,
                endpoint: Some(endpoint),
            }));
        }
        log::warn!(
            "Skipping legacy regional cloud model ID '{trimmed}' because no saved region or endpoint exists for provider '{}'",
            provider.id
        );
    }
    None
}

fn remember_cloud_provider(
    map: &mut BTreeMap<String, SavedCloudAsrProviderConfig>,
    cloud: &SavedCloudAsr,
) {
    map.entry(cloud.provider.clone())
        .or_insert_with(|| SavedCloudAsrProviderConfig {
            model: cloud.model.clone(),
            region: cloud.region.clone(),
            endpoint: cloud.endpoint.clone(),
        });
}

fn extract_legacy_model_ids(raw: Option<Value>) -> Vec<String> {
    let Some(object) = raw.as_ref().and_then(Value::as_object) else {
        return Vec::new();
    };
    let mut ids = Vec::new();
    if let Some(primary) = object
        .get("model")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        ids.push(primary.to_owned());
    }
    if let Some(fallbacks) = object.get("fallbackModels").and_then(Value::as_array) {
        for item in fallbacks {
            if let Some(id) = item
                .as_str()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                && !ids.iter().any(|existing| existing == id)
            {
                ids.push(id.to_owned());
            }
        }
    }
    ids
}

/// Groups a provider's legacy secret keys by their destination secret key (region-specific when a
/// region declares its own `secretKey`, otherwise the provider's `secretKey`), ordering preferred
/// legacy selections first within each group.
fn grouped_legacy_keys_by_target(
    provider: &CloudAsrProviderDescriptor,
    preferred_legacy_ids: &[String],
) -> Vec<(String, Vec<String>)> {
    let mut target_by_legacy: BTreeMap<String, String> = BTreeMap::new();
    for legacy in &provider.legacy_models {
        if let Some(legacy_key) = legacy.legacy_secret_key.as_deref() {
            let target_key = provider.secret_key_for_region(legacy.region.as_deref());
            target_by_legacy
                .entry(legacy_key.to_owned())
                .or_insert_with(|| target_key.to_owned());
        }
    }
    for legacy_key in &provider.legacy_secret_keys {
        target_by_legacy
            .entry(legacy_key.clone())
            .or_insert_with(|| provider.secret_key.clone());
    }

    let mut groups: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut push = |legacy_key: &str| {
        if let Some(target_key) = target_by_legacy.get(legacy_key) {
            let entry = groups.entry(target_key.clone()).or_default();
            if !entry.iter().any(|existing| existing == legacy_key) {
                entry.push(legacy_key.to_owned());
            }
        }
    };

    for model_id in preferred_legacy_ids {
        if let Some(legacy) = provider
            .legacy_models
            .iter()
            .find(|entry| entry.id.as_str() == model_id)
            && let Some(key) = legacy.legacy_secret_key.as_deref()
        {
            push(key);
        }
    }
    for legacy_key in &provider.legacy_secret_keys {
        push(legacy_key);
    }

    groups.into_iter().collect()
}
