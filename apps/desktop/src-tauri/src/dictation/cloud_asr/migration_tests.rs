use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Mutex;

use configuration::{DesktopPlatform, ProductConfig};
use dictation_api::SecretStore;
use dictation_types::{AppError, AppResult, ModelId, SecretString};
use model_store::ModelCatalog;
use serde_json::{Map, Value, json};

use super::migration::{
    LEGACY_CLOUD_ASR_SECRETS_MIGRATED_KEY, migrate_legacy_asr_settings,
    migrate_legacy_cloud_asr_secrets,
};
use crate::dictation::saved::{SavedDictation, SavedFallback};
use crate::dictation::saved_hotkeys::{
    SettingsStore, load_dictation_from_store_with_catalog, save_dictation_to_store,
};
use crate::dictation::{CATALOG_FILE, PRODUCT_FILE, SAVED_KEY};

#[derive(Default)]
struct MemorySettingsStore {
    entries: RefCell<Map<String, Value>>,
    saves: RefCell<usize>,
}

impl MemorySettingsStore {
    fn with_json(initial: Value) -> Self {
        let map = initial.as_object().cloned().unwrap_or_default();
        Self {
            entries: RefCell::new(map),
            saves: RefCell::new(0),
        }
    }

    fn save_count(&self) -> usize {
        *self.saves.borrow()
    }
}

impl SettingsStore for MemorySettingsStore {
    fn get(&self, key: &str) -> Option<Value> {
        self.entries.borrow().get(key).cloned()
    }

    fn set(&self, key: &str, value: Value) {
        self.entries.borrow_mut().insert(key.to_owned(), value);
    }

    fn save(&self) -> AppResult<()> {
        *self.saves.borrow_mut() += 1;
        Ok(())
    }
}

#[derive(Default)]
struct MemorySecretStore {
    entries: Mutex<HashMap<String, SecretString>>,
    fail_on_get: Mutex<Option<String>>,
    fail_on_set: Mutex<Option<String>>,
}

impl MemorySecretStore {
    fn put(&self, key: &str, value: &str) {
        self.entries
            .lock()
            .unwrap()
            .insert(key.to_owned(), SecretString::new(value));
    }

    fn raw(&self, key: &str) -> Option<String> {
        self.entries
            .lock()
            .unwrap()
            .get(key)
            .map(|value| value.expose_secret().to_owned())
    }
}

impl SecretStore for MemorySecretStore {
    fn get_secret(&self, key: &str) -> AppResult<Option<SecretString>> {
        if self.fail_on_get.lock().unwrap().as_deref() == Some(key) {
            return Err(AppError::secret("keychain read failed"));
        }
        Ok(self.entries.lock().unwrap().get(key).cloned())
    }

    fn set_secret(&self, key: &str, secret: SecretString) -> AppResult<()> {
        if self.fail_on_set.lock().unwrap().as_deref() == Some(key) {
            return Err(AppError::secret("keychain write failed"));
        }
        self.entries.lock().unwrap().insert(key.to_owned(), secret);
        Ok(())
    }

    fn delete_secret(&self, key: &str) -> AppResult<bool> {
        Ok(self.entries.lock().unwrap().remove(key).is_some())
    }
}

fn shipped_catalog() -> ModelCatalog {
    ModelCatalog::from_json(CATALOG_FILE).expect("shipped catalog loads")
}

fn test_configs() -> (ProductConfig, crate::InitialSettings) {
    let product = ProductConfig::from_json(PRODUCT_FILE).unwrap();
    let app_initial = crate::app_config().initial_settings;
    (product, app_initial)
}

#[test]
fn both_regional_legacy_secrets_are_preserved_under_distinct_region_keys_after_migration() {
    let catalog = shipped_catalog();
    let regional_provider = catalog
        .cloud_asr_providers()
        .iter()
        .find(|p| p.regions.len() >= 2 && p.legacy_models.len() >= 2)
        .expect("multi-region provider");

    let first_legacy = &regional_provider.legacy_models[0];
    let second_legacy = &regional_provider.legacy_models[1];
    let first_legacy_key = first_legacy.legacy_secret_key.as_ref().unwrap();
    let second_legacy_key = second_legacy.legacy_secret_key.as_ref().unwrap();
    let first_target_key = regional_provider.secret_key_for_region(first_legacy.region.as_deref());
    let second_target_key =
        regional_provider.secret_key_for_region(second_legacy.region.as_deref());
    assert_ne!(first_target_key, second_target_key);

    let secrets = MemorySecretStore::default();
    secrets.put(first_legacy_key, "sk-beijing-account");
    secrets.put(second_legacy_key, "sk-singapore-account");

    let store = MemorySettingsStore::with_json(json!({}));
    migrate_legacy_cloud_asr_secrets(&store, &catalog, &secrets, SAVED_KEY);

    assert_eq!(
        secrets.raw(first_target_key).as_deref(),
        Some("sk-beijing-account")
    );
    assert_eq!(
        secrets.raw(second_target_key).as_deref(),
        Some("sk-singapore-account")
    );
    assert_eq!(secrets.raw(first_legacy_key), None);
    assert_eq!(secrets.raw(second_legacy_key), None);
    assert_eq!(
        store.get(LEGACY_CLOUD_ASR_SECRETS_MIGRATED_KEY),
        Some(Value::Bool(true))
    );
}

#[test]
fn settings_without_legacy_fields_do_not_write_to_disk_on_load() {
    let catalog = shipped_catalog();
    let (product, app_initial) = test_configs();
    let mut fresh = SavedDictation::for_new_user_on(
        &product,
        &app_initial,
        DesktopPlatform::Linux,
        vec!["en".to_owned()],
    )
    .unwrap();
    fresh.engine = Some("cloud".to_owned());
    let store = MemorySettingsStore::with_json(json!({ SAVED_KEY: fresh }));

    let loaded = load_dictation_from_store_with_catalog(
        &store,
        SAVED_KEY,
        &product,
        &catalog,
        DesktopPlatform::Linux,
    )
    .unwrap();
    assert_eq!(loaded.engine.as_deref(), Some("cloud"));
    assert_eq!(
        store.save_count(),
        0,
        "loading settings without legacy fields must not write to disk"
    );
    assert!(store.get("legacyAsrSettingsMigrated").is_none());
}

#[test]
fn legacy_system_audio_and_legacy_asr_fields_migrate_together_in_one_save() {
    let catalog = shipped_catalog();
    let (product, _) = test_configs();
    let local_model = catalog
        .entries()
        .iter()
        .find(|e| e.kind == dictation_types::ModelKind::Asr && !e.provided_by_system)
        .expect("local model");

    let store = MemorySettingsStore::with_json(json!({
        SAVED_KEY: {
            "languages": ["en"],
            "model": local_model.id.as_str(),
            "fallbackModels": [],
            "recordingSource": "system-audio",
            "microphone": null,
            "insertMethod": "paste-with-clipboard-restore",
            "pasteRestoreWaits": {
                "quietAfterReadMs": null,
                "unreadTimeoutMs": null,
                "afterFailedPasteMs": null
            },
            "modelIdleUnloadSecs": 300,
            "hotkeys": [],
            "removeFillers": false,
            "customFillers": []
        }
    }));

    let loaded = load_dictation_from_store_with_catalog(
        &store,
        SAVED_KEY,
        &product,
        &catalog,
        DesktopPlatform::Linux,
    )
    .unwrap();
    assert_eq!(loaded.recording_source.as_deref(), Some("microphone"));
    assert_eq!(loaded.engine.as_deref(), Some("local"));
    assert_eq!(loaded.local_model.as_deref(), Some(local_model.id.as_str()));
    assert_eq!(loaded.model, None);
    assert_eq!(store.save_count(), 1);

    let reloaded = load_dictation_from_store_with_catalog(
        &store,
        SAVED_KEY,
        &product,
        &catalog,
        DesktopPlatform::Linux,
    )
    .unwrap();
    assert_eq!(reloaded.recording_source.as_deref(), Some("microphone"));
    assert_eq!(reloaded.engine.as_deref(), Some("local"));
    assert_eq!(store.save_count(), 1);
}

#[test]
fn legacy_cloud_secrets_migrate_to_provider_keys_and_delete_all_old_keys() {
    let catalog = shipped_catalog();
    let single_provider = catalog
        .cloud_asr_providers()
        .iter()
        .find(|p| p.regions.is_empty() && !p.legacy_secret_keys.is_empty())
        .expect("single-region provider");
    let regional_provider = catalog
        .cloud_asr_providers()
        .iter()
        .find(|p| p.regions.len() >= 2 && p.legacy_secret_keys.len() >= 2)
        .expect("multi-region provider");

    let first_legacy = &regional_provider.legacy_models[0];
    let second_legacy = &regional_provider.legacy_models[1];
    let first_legacy_key = first_legacy.legacy_secret_key.as_ref().unwrap();
    let second_legacy_key = second_legacy.legacy_secret_key.as_ref().unwrap();
    let first_target_key = regional_provider.secret_key_for_region(first_legacy.region.as_deref());
    let second_target_key =
        regional_provider.secret_key_for_region(second_legacy.region.as_deref());

    let secrets = MemorySecretStore::default();
    secrets.put(&single_provider.legacy_secret_keys[0], "sk-single-old");
    secrets.put(first_legacy_key, "sk-region-1");
    secrets.put(second_legacy_key, "sk-region-2");

    let store = MemorySettingsStore::with_json(json!({
        SAVED_KEY: {
            "languages": ["en"],
            "model": second_legacy.id.as_str(),
            "fallbackModels": [single_provider.legacy_models[0].id.as_str()],
            "microphone": null,
            "insertMethod": "paste-with-clipboard-restore",
            "pasteRestoreWaits": {
                "quietAfterReadMs": null,
                "unreadTimeoutMs": null,
                "afterFailedPasteMs": null
            },
            "modelIdleUnloadSecs": 300,
            "hotkeys": [],
            "removeFillers": false,
            "customFillers": []
        }
    }));

    migrate_legacy_cloud_asr_secrets(&store, &catalog, &secrets, SAVED_KEY);

    assert_eq!(
        secrets.raw(&single_provider.secret_key).as_deref(),
        Some("sk-single-old")
    );
    assert_eq!(
        secrets.raw(first_target_key).as_deref(),
        Some("sk-region-1")
    );
    assert_eq!(
        secrets.raw(second_target_key).as_deref(),
        Some("sk-region-2")
    );
    assert_eq!(secrets.raw(&single_provider.legacy_secret_keys[0]), None);
    assert_eq!(secrets.raw(first_legacy_key), None);
    assert_eq!(secrets.raw(second_legacy_key), None);
    assert_eq!(
        store.get(LEGACY_CLOUD_ASR_SECRETS_MIGRATED_KEY),
        Some(Value::Bool(true))
    );
    assert_eq!(store.save_count(), 1);

    secrets.put(&single_provider.legacy_secret_keys[0], "should-not-run");
    migrate_legacy_cloud_asr_secrets(&store, &catalog, &secrets, SAVED_KEY);
    assert_eq!(
        secrets.raw(&single_provider.secret_key).as_deref(),
        Some("sk-single-old")
    );
    assert_eq!(store.save_count(), 1);
}

#[test]
fn failed_secret_write_keeps_legacy_key_and_retries_next_startup() {
    let catalog = shipped_catalog();
    let provider = &catalog.cloud_asr_providers()[0];
    let legacy_key = &provider.legacy_secret_keys[0];

    let secrets = MemorySecretStore::default();
    secrets.put(legacy_key, "sk-precious");
    *secrets.fail_on_set.lock().unwrap() = Some(provider.secret_key.clone());

    let store = MemorySettingsStore::with_json(json!({}));
    migrate_legacy_cloud_asr_secrets(&store, &catalog, &secrets, SAVED_KEY);

    assert_eq!(secrets.raw(legacy_key).as_deref(), Some("sk-precious"));
    assert_eq!(secrets.raw(&provider.secret_key), None);
    assert_eq!(store.get(LEGACY_CLOUD_ASR_SECRETS_MIGRATED_KEY), None);

    *secrets.fail_on_set.lock().unwrap() = None;
    migrate_legacy_cloud_asr_secrets(&store, &catalog, &secrets, SAVED_KEY);
    assert_eq!(
        secrets.raw(&provider.secret_key).as_deref(),
        Some("sk-precious")
    );
    assert_eq!(secrets.raw(legacy_key), None);
    assert_eq!(
        store.get(LEGACY_CLOUD_ASR_SECRETS_MIGRATED_KEY),
        Some(Value::Bool(true))
    );
}

#[test]
fn legacy_settings_migrate_cloud_local_and_system_into_engine_fields_once() {
    let catalog = shipped_catalog();
    let (product, app_initial) = test_configs();
    let regional_provider = catalog
        .cloud_asr_providers()
        .iter()
        .find(|p| p.regions.len() >= 2)
        .expect("regional provider");
    let regional_legacy = &regional_provider.legacy_models[1];
    let expected_region = regional_legacy.region.as_deref().unwrap();
    let expected_endpoint = regional_provider
        .resolve_endpoint(Some(expected_region), None)
        .unwrap();

    let local_model = catalog
        .entries()
        .iter()
        .find(|e| e.kind == dictation_types::ModelKind::Asr && !e.provided_by_system)
        .expect("local model");
    let system_model = catalog
        .entries()
        .iter()
        .find(|e| e.kind == dictation_types::ModelKind::Asr && e.provided_by_system)
        .expect("system model");

    let store = MemorySettingsStore::with_json(json!({
        SAVED_KEY: {
            "languages": ["zh", "en"],
            "model": regional_legacy.id.as_str(),
            "fallbackModels": [local_model.id.as_str(), system_model.id.as_str()],
            "microphone": null,
            "insertMethod": "paste-with-clipboard-restore",
            "pasteRestoreWaits": {
                "quietAfterReadMs": null,
                "unreadTimeoutMs": null,
                "afterFailedPasteMs": null
            },
            "modelIdleUnloadSecs": 300,
            "hotkeys": [],
            "removeFillers": false,
            "customFillers": []
        }
    }));

    let loaded = load_dictation_from_store_with_catalog(
        &store,
        SAVED_KEY,
        &product,
        &catalog,
        DesktopPlatform::Linux,
    )
    .expect("settings loaded");

    assert_eq!(loaded.engine.as_deref(), Some("cloud"));
    assert_eq!(loaded.local_model.as_deref(), Some(local_model.id.as_str()));
    assert_eq!(
        loaded.fallbacks,
        vec![
            SavedFallback::Local {
                model_id: local_model.id.as_str().to_owned()
            },
            SavedFallback::System,
        ]
    );
    assert!(loaded.fallback_engines.is_empty());
    let cloud = loaded.cloud_asr.as_ref().expect("migrated cloud selection");
    assert_eq!(cloud.provider, regional_provider.id.as_str());
    assert_eq!(cloud.model, regional_legacy.remote_model);
    assert_eq!(cloud.region.as_deref(), Some(expected_region));
    assert_eq!(cloud.endpoint.as_deref(), Some(expected_endpoint.as_str()));
    assert!(loaded.cloud_asr_providers.contains_key(&cloud.provider));
    assert_eq!(loaded.model, None);
    assert!(loaded.fallback_models.is_empty());

    assert!(store.get("legacyAsrSettingsMigrated").is_none());
    let saved_json = store.get(SAVED_KEY).unwrap();
    assert!(saved_json.get("model").is_none());
    assert!(saved_json.get("fallbackModels").is_none());
    assert!(saved_json.get("fallbackEngines").is_none());
    assert_eq!(store.save_count(), 1);

    let applied = loaded
        .apply_on_catalog(&product, &app_initial, DesktopPlatform::Linux, &catalog)
        .unwrap();
    let cloud_desc = applied
        .cloud_asrs
        .first()
        .expect("dynamic cloud descriptor");
    assert_eq!(
        cloud_desc.engine_setting("endpoint"),
        Some(expected_endpoint.as_str())
    );
    assert_eq!(
        cloud_desc.engine_setting("secretKey"),
        Some(regional_provider.secret_key_for_region(Some(expected_region)))
    );
    assert_eq!(
        applied.settings.asr_model_order(),
        vec![
            cloud_desc.id.clone(),
            local_model.id.clone(),
            system_model.id.clone(),
        ]
    );

    let mut cleared = loaded;
    cleared.engine = None;
    cleared.fallbacks.clear();
    save_dictation_to_store(&store, SAVED_KEY, &cleared, DesktopPlatform::Linux).unwrap();
    let saves_before = store.save_count();
    let reloaded = load_dictation_from_store_with_catalog(
        &store,
        SAVED_KEY,
        &product,
        &catalog,
        DesktopPlatform::Linux,
    )
    .unwrap();
    assert_eq!(reloaded.engine, None);
    assert!(reloaded.fallbacks.is_empty());
    assert!(reloaded.fallback_engines.is_empty());
    assert_eq!(store.save_count(), saves_before);
}

#[test]
fn legacy_settings_preserve_same_engine_distinct_models_in_fallbacks() {
    let catalog = shipped_catalog();
    let (product, app_initial) = test_configs();
    let local_models: Vec<_> = catalog
        .entries()
        .iter()
        .filter(|e| e.kind == dictation_types::ModelKind::Asr && !e.provided_by_system)
        .collect();
    assert!(local_models.len() >= 2);
    let provider_a = &catalog.cloud_asr_providers()[0];
    let provider_b = &catalog.cloud_asr_providers()[1];
    let cloud_a = &provider_a.legacy_models[0];
    let cloud_b = &provider_b.legacy_models[0];

    let mut saved =
        SavedDictation::for_new_user(&product, &app_initial, vec!["en".to_owned()]).unwrap();
    saved.model = Some(local_models[0].id.as_str().to_owned());
    saved.fallback_models = vec![
        local_models[0].id.as_str().to_owned(),
        local_models[1].id.as_str().to_owned(),
        cloud_a.id.as_str().to_owned(),
        cloud_b.id.as_str().to_owned(),
    ];

    assert!(migrate_legacy_asr_settings(&mut saved, &catalog));
    assert_eq!(saved.engine.as_deref(), Some("local"));
    assert_eq!(
        saved.local_model.as_deref(),
        Some(local_models[0].id.as_str())
    );
    assert!(saved.fallback_engines.is_empty());
    assert_eq!(
        saved.fallbacks,
        vec![
            SavedFallback::Local {
                model_id: local_models[1].id.as_str().to_owned(),
            },
            SavedFallback::Cloud {
                provider: provider_a.id.as_str().to_owned(),
                model: cloud_a.remote_model.clone(),
                region: cloud_a.region.clone(),
                endpoint: provider_a
                    .resolve_endpoint(cloud_a.region.as_deref(), None)
                    .ok(),
            },
            SavedFallback::Cloud {
                provider: provider_b.id.as_str().to_owned(),
                model: cloud_b.remote_model.clone(),
                region: cloud_b.region.clone(),
                endpoint: provider_b
                    .resolve_endpoint(cloud_b.region.as_deref(), None)
                    .ok(),
            },
        ]
    );
    assert!(
        saved
            .cloud_asr_providers
            .contains_key(provider_a.id.as_str())
    );
    assert!(
        saved
            .cloud_asr_providers
            .contains_key(provider_b.id.as_str())
    );

    let applied = saved
        .apply_on_catalog(&product, &app_initial, DesktopPlatform::Linux, &catalog)
        .unwrap();
    assert_eq!(applied.cloud_asrs.len(), 2);
    assert_eq!(
        applied.settings.asr_model_order(),
        vec![
            ModelId::new(local_models[0].id.as_str()),
            ModelId::new(local_models[1].id.as_str()),
            applied.cloud_asrs[0].id.clone(),
            applied.cloud_asrs[1].id.clone(),
        ]
    );
}

#[test]
fn legacy_fallback_engines_migrate_once_using_saved_local_model_and_cloud_asr() {
    let catalog = shipped_catalog();
    let (product, app_initial) = test_configs();
    let local_model = catalog
        .entries()
        .iter()
        .find(|e| e.kind == dictation_types::ModelKind::Asr && !e.provided_by_system)
        .expect("local model");
    let regional = catalog
        .cloud_asr_providers()
        .iter()
        .find(|p| p.regions.len() >= 2)
        .expect("regional provider");
    let region = &regional.regions[0];
    let system_model = catalog
        .entries()
        .iter()
        .find(|e| e.kind == dictation_types::ModelKind::Asr && e.provided_by_system)
        .expect("system model");

    let store = MemorySettingsStore::with_json(json!({
        SAVED_KEY: {
            "languages": ["zh", "en"],
            "engine": "local",
            "localModel": local_model.id.as_str(),
            "cloudAsr": {
                "provider": regional.id.as_str(),
                "model": regional.preset_models[0],
                "region": region.id,
                "endpoint": region.endpoint
            },
            "fallbackEngines": ["local", "cloud", "system", "cloud", "invalid-engine"],
            "microphone": null,
            "insertMethod": "paste-with-clipboard-restore",
            "pasteRestoreWaits": {
                "quietAfterReadMs": null,
                "unreadTimeoutMs": null,
                "afterFailedPasteMs": null
            },
            "modelIdleUnloadSecs": 300,
            "hotkeys": [],
            "removeFillers": false,
            "customFillers": []
        }
    }));

    let loaded = load_dictation_from_store_with_catalog(
        &store,
        SAVED_KEY,
        &product,
        &catalog,
        DesktopPlatform::Macos,
    )
    .expect("settings loaded");
    assert!(loaded.fallback_engines.is_empty());
    assert_eq!(
        loaded.fallbacks,
        vec![
            SavedFallback::Cloud {
                provider: regional.id.as_str().to_owned(),
                model: regional.preset_models[0].clone(),
                region: Some(region.id.clone()),
                endpoint: Some(region.endpoint.clone()),
            },
            SavedFallback::System,
        ]
    );
    let saved_json = store.get(SAVED_KEY).unwrap();
    assert!(saved_json.get("fallbackEngines").is_none());
    assert_eq!(store.save_count(), 1);

    let applied = loaded
        .apply_on_catalog(&product, &app_initial, DesktopPlatform::Macos, &catalog)
        .unwrap();
    assert_eq!(applied.cloud_asrs.len(), 1);
    assert_eq!(
        applied.settings.asr_model_order(),
        vec![
            local_model.id.clone(),
            applied.cloud_asrs[0].id.clone(),
            system_model.id.clone(),
        ]
    );

    let mut cleared = loaded;
    cleared.fallbacks.clear();
    save_dictation_to_store(&store, SAVED_KEY, &cleared, DesktopPlatform::Macos).unwrap();
    let saves_before = store.save_count();
    let reloaded = load_dictation_from_store_with_catalog(
        &store,
        SAVED_KEY,
        &product,
        &catalog,
        DesktopPlatform::Macos,
    )
    .unwrap();
    assert!(reloaded.fallbacks.is_empty());
    assert!(reloaded.fallback_engines.is_empty());
    assert_eq!(store.save_count(), saves_before);
}

#[test]
fn legacy_fallback_engines_skip_unconfigured_local_or_cloud_and_clear_legacy_field() {
    let catalog = shipped_catalog();
    let (product, app_initial) = test_configs();
    let mut saved =
        SavedDictation::for_new_user(&product, &app_initial, vec!["en".to_owned()]).unwrap();
    saved.engine = Some("local".to_owned());
    saved.local_model = None;
    saved.cloud_asr = None;
    saved.fallback_engines = vec!["local".to_owned(), "cloud".to_owned(), "system".to_owned()];

    assert!(migrate_legacy_asr_settings(&mut saved, &catalog));
    assert!(saved.fallback_engines.is_empty());
    assert_eq!(saved.fallbacks, vec![SavedFallback::System]);
    assert!(!migrate_legacy_asr_settings(&mut saved, &catalog));
}

#[test]
fn legacy_regional_dynamic_cloud_id_and_endpoint_only_configs_migrate_once_to_regional_ids() {
    let catalog = shipped_catalog();
    let (product, app_initial) = test_configs();
    let default_provider = catalog
        .cloud_asr_providers()
        .iter()
        .find(|p| p.endpoint.is_some())
        .expect("default-endpoint provider");
    let regional = catalog
        .cloud_asr_providers()
        .iter()
        .find(|p| p.regions.len() >= 2)
        .expect("regional provider");
    let r1 = &regional.regions[1];
    let remote_model = &regional.preset_models[0];
    let legacy_regional_dynamic_id = format!("cloud:{}:{remote_model}", regional.id);
    let legacy_default_dynamic_id = format!(
        "cloud:{}:{}",
        default_provider.id, default_provider.preset_models[0]
    );

    let store = MemorySettingsStore::with_json(json!({
        SAVED_KEY: {
            "languages": ["zh", "en"],
            "model": legacy_regional_dynamic_id,
            "fallbackModels": [legacy_default_dynamic_id],
            "cloudAsrProviders": {
                regional.id.as_str(): {
                    "model": remote_model,
                    "region": r1.id,
                    "endpoint": r1.endpoint
                }
            },
            "microphone": null,
            "insertMethod": "paste-with-clipboard-restore",
            "pasteRestoreWaits": {
                "quietAfterReadMs": null,
                "unreadTimeoutMs": null,
                "afterFailedPasteMs": null
            },
            "modelIdleUnloadSecs": 300,
            "hotkeys": [],
            "removeFillers": false,
            "customFillers": []
        }
    }));

    let loaded = load_dictation_from_store_with_catalog(
        &store,
        SAVED_KEY,
        &product,
        &catalog,
        DesktopPlatform::Macos,
    )
    .expect("migrated settings");
    assert_eq!(loaded.engine.as_deref(), Some("cloud"));
    let cloud = loaded.cloud_asr.as_ref().expect("migrated regional cloud");
    assert_eq!(cloud.provider, regional.id.as_str());
    assert_eq!(cloud.region.as_deref(), Some(r1.id.as_str()));
    assert_eq!(cloud.endpoint.as_deref(), Some(r1.endpoint.as_str()));
    assert_eq!(store.save_count(), 1);

    let applied = loaded
        .apply_on_catalog(&product, &app_initial, DesktopPlatform::Macos, &catalog)
        .unwrap();
    assert_eq!(
        applied.settings.asr_model_order(),
        vec![
            ModelId::new(format!("cloud:{}:{}:{remote_model}", regional.id, r1.id)),
            ModelId::new(format!(
                "cloud:{}:{}",
                default_provider.id, default_provider.preset_models[0]
            )),
        ]
    );

    let saves_before = store.save_count();
    let _reloaded = load_dictation_from_store_with_catalog(
        &store,
        SAVED_KEY,
        &product,
        &catalog,
        DesktopPlatform::Macos,
    )
    .unwrap();
    assert_eq!(store.save_count(), saves_before);

    let mut endpoint_only =
        SavedDictation::for_new_user(&product, &app_initial, vec!["en".to_owned()]).unwrap();
    endpoint_only.engine = Some("cloud".to_owned());
    endpoint_only.cloud_asr = Some(crate::dictation::saved::SavedCloudAsr {
        provider: regional.id.as_str().to_owned(),
        model: remote_model.clone(),
        region: None,
        endpoint: Some(r1.endpoint.clone()),
    });
    endpoint_only.fallbacks = vec![SavedFallback::Cloud {
        provider: regional.id.as_str().to_owned(),
        model: remote_model.clone(),
        region: None,
        endpoint: Some(regional.regions[0].endpoint.clone()),
    }];
    assert!(migrate_legacy_asr_settings(&mut endpoint_only, &catalog));
    assert_eq!(
        endpoint_only
            .cloud_asr
            .as_ref()
            .and_then(|c| c.region.as_deref()),
        Some(r1.id.as_str())
    );
    assert_eq!(
        endpoint_only.fallbacks,
        vec![SavedFallback::Cloud {
            provider: regional.id.as_str().to_owned(),
            model: remote_model.clone(),
            region: Some(regional.regions[0].id.clone()),
            endpoint: Some(regional.regions[0].endpoint.clone()),
        }]
    );
    assert!(!migrate_legacy_asr_settings(&mut endpoint_only, &catalog));
}
