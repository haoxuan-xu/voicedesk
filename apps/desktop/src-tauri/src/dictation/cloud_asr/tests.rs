use std::collections::HashMap;
use std::sync::Mutex;

use configuration::ProductConfig;
use dictation_api::SecretStore;
use dictation_types::{AppResult, ErrorKind, SecretString};
use model_store::ModelCatalog;

use super::*;
use crate::dictation::{CATALOG_FILE, PRODUCT_FILE};

#[derive(Default)]
struct MemorySecretStore {
    entries: Mutex<HashMap<String, SecretString>>,
}

impl MemorySecretStore {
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
        Ok(self.entries.lock().unwrap().get(key).cloned())
    }

    fn set_secret(&self, key: &str, secret: SecretString) -> AppResult<()> {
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

fn new_saved() -> SavedDictation {
    let product = ProductConfig::from_json(PRODUCT_FILE).unwrap();
    let app_initial = crate::app_config().initial_settings;
    SavedDictation::for_new_user(&product, &app_initial, vec!["en".to_owned()]).unwrap()
}

#[test]
fn list_provider_views_exposes_providers_regions_presets_and_secret_presence_without_secret_values()
{
    let catalog = shipped_catalog();
    let secrets = MemorySecretStore::default();
    let first_provider = &catalog.cloud_asr_providers()[0];
    secrets
        .set_secret(
            &first_provider.secret_key,
            SecretString::new("sk-top-secret"),
        )
        .unwrap();

    let views = list_provider_views(&catalog, &secrets, None);
    assert!(views.len() >= 3);
    let json_text = serde_json::to_string(&views).unwrap();
    assert!(!json_text.contains("sk-top-secret"));

    let first_view = views
        .iter()
        .find(|view| view.id == first_provider.id.as_str())
        .unwrap();
    assert!(first_view.has_secret);
    assert!(!first_view.preset_models.is_empty());
    assert!(!first_view.languages.is_empty());

    let regional = views.iter().find(|view| view.regions.len() >= 2).unwrap();
    assert!(!regional.has_secret);
    assert!(regional.default_endpoint.is_none());
    assert!(
        regional
            .regions
            .iter()
            .all(|r| !r.localized_names.is_empty())
    );
}

#[test]
fn save_provider_config_validates_inputs_supports_custom_models_and_preserves_other_providers() {
    let catalog = shipped_catalog();
    let secrets = MemorySecretStore::default();
    let p1 = catalog
        .cloud_asr_providers()
        .iter()
        .find(|p| p.endpoint.is_some())
        .expect("provider with default endpoint");
    let p2 = catalog
        .cloud_asr_providers()
        .iter()
        .find(|p| p.regions.len() >= 2)
        .expect("multi-region provider");

    let err = save_provider_config(
        &catalog,
        &secrets,
        new_saved(),
        SaveCloudAsrProviderInput {
            provider: p1.id.as_str().to_owned(),
            model: p1.preset_models[0].clone(),
            region: None,
            endpoint: None,
            api_key: None,
            clear_api_key: false,
            activate_as_cloud_model: true,
            activate_as_primary_engine: true,
        },
    )
    .err()
    .expect("missing secret must fail");
    assert_eq!(err.kind, ErrorKind::SecretMissing);

    let err = save_provider_config(
        &catalog,
        &secrets,
        new_saved(),
        SaveCloudAsrProviderInput {
            provider: p1.id.as_str().to_owned(),
            model: "custom-model".to_owned(),
            region: None,
            endpoint: Some("https://not-websocket.invalid".to_owned()),
            api_key: Some("sk-should-not-write".to_owned()),
            clear_api_key: false,
            activate_as_cloud_model: true,
            activate_as_primary_engine: false,
        },
    )
    .err()
    .expect("invalid endpoint must fail");
    assert_eq!(err.kind, ErrorKind::Validation);
    assert_eq!(secrets.raw(&p1.secret_key), None);

    let mut initial = new_saved();
    initial.fallbacks = vec![
        crate::dictation::saved::SavedFallback::Cloud {
            provider: p1.id.as_str().to_owned(),
            model: "custom-model-v9".to_owned(),
            region: None,
            endpoint: p1.endpoint.clone(),
        },
        crate::dictation::saved::SavedFallback::Cloud {
            provider: p2.id.as_str().to_owned(),
            model: p2.preset_models[0].clone(),
            region: Some(p2.regions[0].id.clone()),
            endpoint: Some(p2.regions[0].endpoint.clone()),
        },
        crate::dictation::saved::SavedFallback::Local {
            model_id: "qwen3-asr-1.7b-q8-0".to_owned(),
        },
    ];
    let res1 = save_provider_config(
        &catalog,
        &secrets,
        initial,
        SaveCloudAsrProviderInput {
            provider: p1.id.as_str().to_owned(),
            model: "custom-model-v9".to_owned(),
            region: None,
            endpoint: None,
            api_key: Some("  sk-p1-secret  ".to_owned()),
            clear_api_key: false,
            activate_as_cloud_model: true,
            activate_as_primary_engine: true,
        },
    )
    .unwrap();
    assert!(res1.view.has_secret);
    assert_eq!(secrets.raw(&p1.secret_key).as_deref(), Some("sk-p1-secret"));
    assert_eq!(res1.settings.engine.as_deref(), Some("cloud"));
    assert_eq!(
        res1.settings.fallbacks,
        vec![
            crate::dictation::saved::SavedFallback::Cloud {
                provider: p2.id.as_str().to_owned(),
                model: p2.preset_models[0].clone(),
                region: Some(p2.regions[0].id.clone()),
                endpoint: Some(p2.regions[0].endpoint.clone()),
            },
            crate::dictation::saved::SavedFallback::Local {
                model_id: "qwen3-asr-1.7b-q8-0".to_owned(),
            },
        ]
    );
    let cloud1 = res1.settings.cloud_asr.as_ref().unwrap();
    assert_eq!(cloud1.provider, p1.id.as_str());
    assert_eq!(cloud1.model, "custom-model-v9");
    assert_eq!(cloud1.endpoint, p1.endpoint);

    let region2 = &p2.regions[1];
    let region2_secret_key = p2.secret_key_for_region(Some(&region2.id));
    let res2 = save_provider_config(
        &catalog,
        &secrets,
        res1.settings,
        SaveCloudAsrProviderInput {
            provider: p2.id.as_str().to_owned(),
            model: p2.preset_models[0].clone(),
            region: Some(region2.id.clone()),
            endpoint: None,
            api_key: Some("sk-p2-secret".to_owned()),
            clear_api_key: false,
            activate_as_cloud_model: true,
            activate_as_primary_engine: false,
        },
    )
    .unwrap();
    assert!(
        res2.view
            .regions
            .iter()
            .find(|r| r.id == region2.id)
            .unwrap()
            .has_secret
    );
    assert_eq!(
        secrets.raw(region2_secret_key).as_deref(),
        Some("sk-p2-secret")
    );
    let cloud2 = res2.settings.cloud_asr.as_ref().unwrap();
    assert_eq!(cloud2.provider, p2.id.as_str());
    assert_eq!(cloud2.region.as_deref(), Some(region2.id.as_str()));
    assert_eq!(cloud2.endpoint.as_deref(), Some(region2.endpoint.as_str()));
    assert_eq!(
        res2.settings
            .cloud_asr_providers
            .get(p1.id.as_str())
            .map(|c| c.model.as_str()),
        Some("custom-model-v9")
    );

    let res3 = save_provider_config(
        &catalog,
        &secrets,
        res2.settings,
        SaveCloudAsrProviderInput {
            provider: p2.id.as_str().to_owned(),
            model: "custom-p2-model".to_owned(),
            region: Some(region2.id.clone()),
            endpoint: Some("wss://proxy.example.invalid/ws".to_owned()),
            api_key: Some("sk-p2-custom".to_owned()),
            clear_api_key: false,
            activate_as_cloud_model: true,
            activate_as_primary_engine: false,
        },
    )
    .unwrap();
    let cloud3 = res3.settings.cloud_asr.as_ref().unwrap();
    assert_eq!(cloud3.region, None);
    assert_eq!(
        cloud3.endpoint.as_deref(),
        Some("wss://proxy.example.invalid/ws")
    );
    assert_eq!(
        secrets.raw(region2_secret_key).as_deref(),
        Some("sk-p2-secret")
    );
    assert_eq!(secrets.raw(&p2.secret_key).as_deref(), Some("sk-p2-custom"));

    let res4 = save_provider_config(
        &catalog,
        &secrets,
        res3.settings,
        SaveCloudAsrProviderInput {
            provider: p2.id.as_str().to_owned(),
            model: "custom-p2-model".to_owned(),
            region: None,
            endpoint: Some("wss://proxy.example.invalid/ws".to_owned()),
            api_key: None,
            clear_api_key: true,
            activate_as_cloud_model: false,
            activate_as_primary_engine: false,
        },
    )
    .unwrap();
    assert!(!res4.view.has_secret);
    assert_eq!(secrets.raw(&p2.secret_key), None);
    assert_eq!(
        secrets.raw(region2_secret_key).as_deref(),
        Some("sk-p2-secret")
    );
    assert_eq!(
        res4.settings
            .cloud_asr_providers
            .get(p2.id.as_str())
            .map(|c| c.model.as_str()),
        Some("custom-p2-model")
    );
}
