use std::collections::HashMap;
use std::sync::Mutex;

use configuration::ProductConfig;
use dictation_types::{
    ErrorKind, LlmCapability, ModelDescriptor, ModelKind, PlatformTarget, ProviderId,
};

use super::*;
use crate::dictation::saved::SavedCloudAsr;
use crate::dictation::{CATALOG_FILE, PRODUCT_FILE, platform::UnsupportedSecretStore};

#[derive(Default)]
struct MemorySecretStore {
    entries: Mutex<HashMap<String, SecretString>>,
    forced_error: Mutex<Option<AppError>>,
}

impl SecretStore for MemorySecretStore {
    fn get_secret(&self, key: &str) -> AppResult<Option<SecretString>> {
        if let Some(err) = self.forced_error.lock().unwrap().clone() {
            return Err(err);
        }
        Ok(self.entries.lock().unwrap().get(key).cloned())
    }

    fn set_secret(&self, key: &str, secret: SecretString) -> AppResult<()> {
        if let Some(err) = self.forced_error.lock().unwrap().clone() {
            return Err(err);
        }
        self.entries.lock().unwrap().insert(key.to_owned(), secret);
        Ok(())
    }

    fn delete_secret(&self, key: &str) -> AppResult<bool> {
        if let Some(err) = self.forced_error.lock().unwrap().clone() {
            return Err(err);
        }
        Ok(self.entries.lock().unwrap().remove(key).is_some())
    }
}

fn shipped_catalog() -> ModelCatalog {
    ModelCatalog::from_json(CATALOG_FILE).expect("shipped catalog loads")
}

fn shipped_cloud_keys(catalog: &ModelCatalog) -> Vec<(String, String)> {
    catalog
        .cloud_asr_providers()
        .iter()
        .flat_map(|provider| {
            provider
                .all_secret_keys()
                .into_iter()
                .map(|key| (provider.id.as_str().to_owned(), key.to_owned()))
        })
        .collect()
}

#[test]
fn save_check_and_remove_roundtrip_for_every_shipped_cloud_key() {
    let catalog = shipped_catalog();
    let keys = shipped_cloud_keys(&catalog);
    assert!(keys.len() >= 2, "shipped catalog lists cloud entries");
    let store = MemorySecretStore::default();

    for (_, key) in &keys {
        assert!(!check_secret(&catalog, &store, key).unwrap());
        save_secret(&catalog, &store, key, "secret-value".to_owned()).unwrap();
        assert!(check_secret(&catalog, &store, key).unwrap());
        assert!(remove_secret(&catalog, &store, key).unwrap());
        assert!(!remove_secret(&catalog, &store, key).unwrap());
        assert!(!check_secret(&catalog, &store, key).unwrap());
    }
}

#[test]
fn blank_secrets_and_unknown_or_blank_keys_are_refused() {
    let catalog = shipped_catalog();
    let (_, valid_key) = shipped_cloud_keys(&catalog).into_iter().next().unwrap();
    let store = MemorySecretStore::default();

    for blank in ["", "   ", "\t"] {
        assert_eq!(
            save_secret(&catalog, &store, &valid_key, blank.to_owned())
                .unwrap_err()
                .kind,
            ErrorKind::Validation
        );
        assert_eq!(
            check_secret(&catalog, &store, blank).unwrap_err().kind,
            ErrorKind::Validation
        );
    }

    assert_eq!(
        check_secret(&catalog, &store, &format!(" {valid_key} "))
            .unwrap_err()
            .kind,
        ErrorKind::Validation
    );
    assert_eq!(
        save_secret(&catalog, &store, "undeclared.key", "token".to_owned())
            .unwrap_err()
            .kind,
        ErrorKind::NotFound
    );
    assert_eq!(
        remove_secret(&catalog, &store, "undeclared.key")
            .unwrap_err()
            .kind,
        ErrorKind::NotFound
    );
    assert_eq!(
        check_secret(&catalog, &store, "undeclared.key")
            .unwrap_err()
            .kind,
        ErrorKind::NotFound
    );
}

#[test]
fn save_secret_trims_surrounding_whitespace_before_storing() {
    let catalog = shipped_catalog();
    let (_, valid_key) = shipped_cloud_keys(&catalog).into_iter().next().unwrap();
    let store = MemorySecretStore::default();

    save_secret(
        &catalog,
        &store,
        &valid_key,
        "  \t sk-trimmed-token \r\n ".to_owned(),
    )
    .unwrap();
    let stored = store
        .get_secret(&valid_key)
        .unwrap()
        .expect("secret was stored");
    assert_eq!(stored.expose_secret(), "sk-trimmed-token");
}

#[test]
fn underlying_secret_store_errors_and_unsupported_platforms_propagate() {
    let catalog = shipped_catalog();
    let (_, valid_key) = shipped_cloud_keys(&catalog).into_iter().next().unwrap();

    let unsupported = UnsupportedSecretStore;
    assert_eq!(
        check_secret(&catalog, &unsupported, &valid_key)
            .unwrap_err()
            .kind,
        ErrorKind::Unsupported
    );
    assert_eq!(
        save_secret(&catalog, &unsupported, &valid_key, "token".to_owned())
            .unwrap_err()
            .kind,
        ErrorKind::Unsupported
    );
    assert_eq!(
        remove_secret(&catalog, &unsupported, &valid_key)
            .unwrap_err()
            .kind,
        ErrorKind::Unsupported
    );

    let failing = MemorySecretStore::default();
    *failing.forced_error.lock().unwrap() = Some(AppError::secret("keychain locked"));
    assert_eq!(
        check_secret(&catalog, &failing, &valid_key)
            .unwrap_err()
            .kind,
        ErrorKind::SecretStore
    );
    let mapped = problem(check_secret(&catalog, &failing, &valid_key).expect_err("failing store"));
    assert_eq!(
        serde_json::to_value(&mapped).unwrap()["reason"],
        serde_json::json!("secretStore")
    );
}

#[test]
fn saved_uses_secret_key_detects_cloud_provider_and_llm_cloud_models() {
    let base = shipped_catalog();
    let mut entries = base.entries().to_vec();
    let llm_id = "synthetic-cloud-llm".to_owned();
    let llm_key = "synthetic.llm.api_key".to_owned();
    entries.push(ModelDescriptor {
        id: ModelId::new(&llm_id),
        name: "Synthetic Cloud LLM".to_owned(),
        kind: ModelKind::Llm,
        engine: ProviderId::new("synthetic-cloud"),
        group: None,
        license: None,
        capabilities: vec![LlmCapability::Correct, LlmCapability::Translate],
        recommended_for: Vec::new(),
        files: Vec::new(),
        provided_by_system: false,
        runs_in_cloud: true,
        named_paths: Vec::new(),
        engine_settings: vec![(SECRET_KEY.to_owned(), llm_key.clone())],
        supported_platforms: vec![PlatformTarget::MacosArm64, PlatformTarget::LinuxX64],
        supported_languages: Vec::new(),
    });
    let catalog =
        ModelCatalog::with_cloud_asr_providers(entries, base.cloud_asr_providers().to_vec())
            .unwrap();
    let asr_pairs = shipped_cloud_keys(&catalog);
    let (first_provider, first_key) = &asr_pairs[0];
    let (second_provider, second_key) = &asr_pairs[1];
    let llm_id = &llm_id;
    let llm_key = &llm_key;
    let product = ProductConfig::from_json(PRODUCT_FILE).unwrap();
    let app_initial = crate::app_config().initial_settings;

    let mut saved =
        SavedDictation::for_new_user(&product, &app_initial, vec!["en".to_owned()]).unwrap();
    assert!(!saved_uses_secret_key(&catalog, &saved, first_key));
    assert!(!saved_uses_secret_key(&catalog, &saved, llm_key));

    saved.engine = Some("cloud".to_owned());
    saved.cloud_asr = Some(SavedCloudAsr {
        provider: first_provider.clone(),
        model: "m1".to_owned(),
        region: None,
        endpoint: None,
    });
    assert!(saved_uses_secret_key(&catalog, &saved, first_key));
    assert!(!saved_uses_secret_key(&catalog, &saved, second_key));

    saved.engine = Some("local".to_owned());
    saved.cloud_asr = None;
    saved.fallbacks = vec![crate::dictation::saved::SavedFallback::Cloud {
        provider: second_provider.clone(),
        model: "m2".to_owned(),
        region: None,
        endpoint: None,
    }];
    assert!(saved_uses_secret_key(&catalog, &saved, second_key));

    if let Some(regional) = catalog
        .cloud_asr_providers()
        .iter()
        .find(|provider| provider.regions.len() >= 2)
    {
        let r0 = &regional.regions[0];
        let r1 = &regional.regions[1];
        saved.cloud_asr = Some(SavedCloudAsr {
            provider: regional.id.as_str().to_owned(),
            model: regional.preset_models[0].clone(),
            region: Some(r0.id.clone()),
            endpoint: Some(r0.endpoint.clone()),
        });
        saved.fallbacks.clear();
        assert!(saved_uses_secret_key(
            &catalog,
            &saved,
            regional.secret_key_for_region(Some(&r0.id))
        ));
        assert!(!saved_uses_secret_key(
            &catalog,
            &saved,
            regional.secret_key_for_region(Some(&r1.id))
        ));

        saved.fallbacks = vec![crate::dictation::saved::SavedFallback::Cloud {
            provider: regional.id.as_str().to_owned(),
            model: regional.preset_models[0].clone(),
            region: Some(r1.id.clone()),
            endpoint: Some(r1.endpoint.clone()),
        }];
        assert!(saved_uses_secret_key(
            &catalog,
            &saved,
            regional.secret_key_for_region(Some(&r1.id))
        ));
    }

    saved.llm_model = Some(llm_id.clone());
    assert!(saved_uses_secret_key(&catalog, &saved, llm_key));

    saved.llm_model = None;
    saved.translation_llm_model = Some(llm_id.clone());
    assert!(saved_uses_secret_key(&catalog, &saved, llm_key));

    saved.translation_llm_model = None;
    saved.ask_llm_model = Some(llm_id.clone());
    assert!(saved_uses_secret_key(&catalog, &saved, llm_key));

    let store = MemorySecretStore::default();
    let mut applied = 0usize;
    save_secret_and_reapply(
        &catalog,
        &store,
        llm_key,
        "sk-llm".to_owned(),
        Some(&saved),
        |_| {
            applied += 1;
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(applied, 1);

    let removed = remove_secret_and_reapply(&catalog, &store, llm_key, Some(&saved), |_| {
        applied += 1;
        Ok(())
    })
    .unwrap();
    assert!(removed);
    assert_eq!(applied, 2);
}

#[test]
fn delete_secret_reapplies_after_removal_only_when_saved_settings_reference_it() {
    let catalog = shipped_catalog();
    let pairs = shipped_cloud_keys(&catalog);
    let (first_provider, first_key) = &pairs[0];
    let (second_provider, second_key) = &pairs[1];
    let product = ProductConfig::from_json(PRODUCT_FILE).unwrap();
    let app_initial = crate::app_config().initial_settings;

    let store = MemorySecretStore::default();
    let mut saved =
        SavedDictation::for_new_user(&product, &app_initial, vec!["en".to_owned()]).unwrap();

    save_secret(&catalog, &store, first_key, "token-1".to_owned()).unwrap();
    let mut applied = 0usize;
    let removed = remove_secret_and_reapply(&catalog, &store, first_key, None, |_| {
        applied += 1;
        Ok(())
    })
    .unwrap();
    assert!(removed);
    assert_eq!(applied, 0);

    saved.engine = Some("cloud".to_owned());
    saved.cloud_asr = Some(SavedCloudAsr {
        provider: first_provider.clone(),
        model: "m1".to_owned(),
        region: None,
        endpoint: None,
    });
    save_secret(&catalog, &store, first_key, "token-primary".to_owned()).unwrap();
    let mut seen_secret_present = None;
    let removed =
        remove_secret_and_reapply(&catalog, &store, first_key, Some(&saved), |reapplied| {
            applied += 1;
            assert_eq!(
                reapplied
                    .cloud_asr
                    .as_ref()
                    .map(|choice| choice.provider.as_str()),
                Some(first_provider.as_str())
            );
            seen_secret_present = Some(store.has_secret(first_key).unwrap());
            Ok(())
        })
        .unwrap();
    assert!(removed);
    assert_eq!(applied, 1);
    assert_eq!(seen_secret_present, Some(false));

    saved.engine = Some("local".to_owned());
    saved.cloud_asr = None;
    saved.fallbacks = vec![crate::dictation::saved::SavedFallback::Cloud {
        provider: second_provider.clone(),
        model: "m2".to_owned(),
        region: None,
        endpoint: None,
    }];
    save_secret(&catalog, &store, second_key, "token-fallback".to_owned()).unwrap();
    let mut fallback_applied = 0usize;
    let removed = remove_secret_and_reapply(&catalog, &store, second_key, Some(&saved), |_| {
        fallback_applied += 1;
        assert!(!store.has_secret(second_key).unwrap());
        Ok(())
    })
    .unwrap();
    assert!(removed);
    assert_eq!(fallback_applied, 1);

    saved.engine = None;
    saved.cloud_asr = None;
    saved.fallbacks.clear();
    saved.fallback_engines.clear();
    save_secret(&catalog, &store, first_key, "token-unused".to_owned()).unwrap();
    let mut unreferenced_applied = 0usize;
    let removed = remove_secret_and_reapply(&catalog, &store, first_key, Some(&saved), |_| {
        unreferenced_applied += 1;
        Ok(())
    })
    .unwrap();
    assert!(removed);
    assert_eq!(unreferenced_applied, 0);
}

#[test]
fn secret_mutations_skip_reapply_on_store_error_and_propagate_apply_errors() {
    let catalog = shipped_catalog();
    let pairs = shipped_cloud_keys(&catalog);
    let (first_provider, first_key) = &pairs[0];
    let product = ProductConfig::from_json(PRODUCT_FILE).unwrap();
    let app_initial = crate::app_config().initial_settings;

    let mut saved =
        SavedDictation::for_new_user(&product, &app_initial, vec!["en".to_owned()]).unwrap();
    saved.engine = Some("cloud".to_owned());
    saved.cloud_asr = Some(SavedCloudAsr {
        provider: first_provider.clone(),
        model: "m1".to_owned(),
        region: None,
        endpoint: None,
    });

    let failing = MemorySecretStore::default();
    *failing.forced_error.lock().unwrap() = Some(AppError::secret("keychain locked"));
    let mut applied = 0usize;
    let save_err = save_secret_and_reapply(
        &catalog,
        &failing,
        first_key,
        "token".to_owned(),
        Some(&saved),
        |_| {
            applied += 1;
            Ok(())
        },
    )
    .unwrap_err();
    assert_eq!(save_err.kind, ErrorKind::SecretStore);
    let delete_err = remove_secret_and_reapply(&catalog, &failing, first_key, Some(&saved), |_| {
        applied += 1;
        Ok(())
    })
    .unwrap_err();
    assert_eq!(delete_err.kind, ErrorKind::SecretStore);
    assert_eq!(applied, 0);

    let store = MemorySecretStore::default();
    save_secret_and_reapply(
        &catalog,
        &store,
        first_key,
        "token".to_owned(),
        Some(&saved),
        |_| {
            applied += 1;
            assert!(store.has_secret(first_key).unwrap());
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(applied, 1);

    let apply_err = remove_secret_and_reapply(&catalog, &store, first_key, Some(&saved), |_| {
        Err(AppError::internal("apply failed"))
    })
    .unwrap_err();
    assert_eq!(apply_err.kind, ErrorKind::Internal);
    assert!(!store.has_secret(first_key).unwrap());
}
