use std::collections::HashMap;
use std::sync::Mutex;

use dictation_api::SecretStore;
use dictation_types::{AppError, AppResult, ErrorKind, LlmCapability, SecretString};
use model_store::ModelCatalog;
use serde_json::Value;

use super::*;
use crate::LlmPresetConfig;
use crate::dictation::saved_hotkeys::SettingsStore;

#[derive(Default)]
pub(super) struct MemoryStore {
    values: Mutex<HashMap<String, Value>>,
    fail_save: Mutex<bool>,
}

impl MemoryStore {
    pub(super) fn get_value(&self, key: &str) -> Option<Value> {
        self.values.lock().unwrap().get(key).cloned()
    }

    pub(super) fn set_fail_save(&self, fail: bool) {
        *self.fail_save.lock().unwrap() = fail;
    }
}

impl SettingsStore for MemoryStore {
    fn get(&self, key: &str) -> Option<Value> {
        self.values.lock().unwrap().get(key).cloned()
    }

    fn set(&self, key: &str, value: Value) {
        self.values.lock().unwrap().insert(key.to_owned(), value);
    }

    fn save(&self) -> AppResult<()> {
        if *self.fail_save.lock().unwrap() {
            return Err(AppError::storage("simulated settings write error"));
        }
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct MemorySecrets {
    values: Mutex<HashMap<String, SecretString>>,
    fail_with: Mutex<Option<AppError>>,
    read_calls: Mutex<usize>,
}

impl MemorySecrets {
    pub(super) fn put(&self, key: &str, secret: &str) {
        self.values
            .lock()
            .unwrap()
            .insert(key.to_owned(), SecretString::new(secret));
    }

    pub(super) fn raw(&self, key: &str) -> Option<String> {
        self.values
            .lock()
            .unwrap()
            .get(key)
            .map(|secret| secret.expose_secret().to_owned())
    }

    pub(super) fn set_error(&self, error: Option<AppError>) {
        *self.fail_with.lock().unwrap() = error;
    }

    pub(super) fn reads(&self) -> usize {
        *self.read_calls.lock().unwrap()
    }
}

impl SecretStore for MemorySecrets {
    fn get_secret(&self, key: &str) -> AppResult<Option<SecretString>> {
        *self.read_calls.lock().unwrap() += 1;
        if let Some(error) = self.fail_with.lock().unwrap().clone() {
            return Err(error);
        }
        Ok(self.values.lock().unwrap().get(key).cloned())
    }

    fn set_secret(&self, key: &str, secret: SecretString) -> AppResult<()> {
        if let Some(error) = self.fail_with.lock().unwrap().clone() {
            return Err(error);
        }
        self.values.lock().unwrap().insert(key.to_owned(), secret);
        Ok(())
    }

    fn delete_secret(&self, key: &str) -> AppResult<bool> {
        if let Some(error) = self.fail_with.lock().unwrap().clone() {
            return Err(error);
        }
        Ok(self.values.lock().unwrap().remove(key).is_some())
    }
}

pub(super) fn shipped_catalog() -> ModelCatalog {
    ModelCatalog::from_json(crate::dictation::CATALOG_FILE).expect("shipped catalog loads")
}

pub(super) fn shipped_presets() -> Vec<LlmPresetConfig> {
    crate::app_config().llm_presets
}

#[test]
fn upsert_and_delete_manage_unauthenticated_and_keyed_models_without_writing_secrets_to_settings() {
    let catalog = shipped_catalog();
    let presets = shipped_presets();
    let store = MemoryStore::default();
    let secrets = MemorySecrets::default();
    let mut entries = Vec::new();

    let (local_saved, local_desc) = upsert_custom_llm(
        &store,
        &presets,
        &catalog,
        &secrets,
        &mut entries,
        SaveCustomLlmInput {
            id: None,
            name: "   ".to_owned(),
            preset_id: None,
            endpoint: "http://localhost:11434/v1".to_owned(),
            remote_model: "local-qwen:8b".to_owned(),
            api_key: Some("   ".to_owned()),
            clear_api_key: false,
            capabilities: vec![
                "correct".to_owned(),
                "translate".to_owned(),
                "ask".to_owned(),
            ],
        },
    )
    .unwrap();
    assert_eq!(local_saved.name, None);
    assert_eq!(local_saved.effective_name(), "local-qwen:8b");
    assert_eq!(local_desc.name, "local-qwen:8b");
    assert_eq!(local_saved.secret_key, None);
    let local_spec = llm_cloud::parse_model_spec(&local_desc).unwrap();
    assert_eq!(local_spec.reasoning_effort, None);
    assert_eq!(local_spec.caps.max_context_tokens, None);
    assert_eq!(secrets.reads(), 0);
    assert_eq!(
        local_desc.capabilities,
        vec![
            LlmCapability::Correct,
            LlmCapability::Translate,
            LlmCapability::Ask,
        ]
    );

    let (local_updated, local_updated_desc) = upsert_custom_llm(
        &store,
        &presets,
        &catalog,
        &secrets,
        &mut entries,
        SaveCustomLlmInput {
            id: Some(local_saved.id.clone()),
            name: String::new(),
            preset_id: None,
            endpoint: "http://localhost:11434/v1".to_owned(),
            remote_model: "local-qwen:14b".to_owned(),
            api_key: None,
            clear_api_key: false,
            capabilities: vec![
                "correct".to_owned(),
                "translate".to_owned(),
                "ask".to_owned(),
            ],
        },
    )
    .unwrap();
    assert_eq!(local_updated.name, None);
    assert_eq!(local_updated.effective_name(), "local-qwen:14b");
    assert_eq!(local_updated_desc.name, "local-qwen:14b");

    let keyed_preset = presets
        .iter()
        .find(|preset| preset.reasoning_effort.is_some())
        .expect("shipped preset with reasoning_effort");
    let (first_cloud, first_desc) = upsert_custom_llm(
        &store,
        &presets,
        &catalog,
        &secrets,
        &mut entries,
        SaveCustomLlmInput {
            id: None,
            name: "Fast Model".to_owned(),
            preset_id: Some(keyed_preset.id.clone()),
            endpoint: keyed_preset.endpoint.clone(),
            remote_model: keyed_preset.recommended_model.clone(),
            api_key: Some("  sk-first-secret  ".to_owned()),
            clear_api_key: false,
            capabilities: vec!["correct".to_owned()],
        },
    )
    .unwrap();
    let first_spec = llm_cloud::parse_model_spec(&first_desc).unwrap();
    assert_eq!(first_spec.reasoning_effort, keyed_preset.reasoning_effort);
    assert_eq!(
        first_spec.caps.max_context_tokens,
        keyed_preset.max_context_tokens
    );
    let (second_cloud, second_desc) = upsert_custom_llm(
        &store,
        &presets,
        &catalog,
        &secrets,
        &mut entries,
        SaveCustomLlmInput {
            id: None,
            name: "Strong Translator".to_owned(),
            preset_id: None,
            endpoint: "https://api.example.invalid/v1".to_owned(),
            remote_model: "model-strong".to_owned(),
            api_key: Some("sk-second-secret".to_owned()),
            clear_api_key: false,
            capabilities: vec!["translate".to_owned(), "ask".to_owned()],
        },
    )
    .unwrap();
    assert_eq!(
        llm_cloud::parse_model_spec(&second_desc)
            .unwrap()
            .reasoning_effort,
        None
    );
    assert_ne!(first_cloud.id, second_cloud.id);
    assert_ne!(first_cloud.secret_key, second_cloud.secret_key);
    let first_key = first_cloud.secret_key.as_deref().unwrap().to_owned();
    let second_key = second_cloud.secret_key.as_deref().unwrap().to_owned();
    assert_eq!(secrets.raw(&first_key).as_deref(), Some("sk-first-secret"));
    assert_eq!(
        secrets.raw(&second_key).as_deref(),
        Some("sk-second-secret")
    );

    let persisted = store.get_value(CUSTOM_LLMS_KEY).unwrap().to_string();
    assert!(!persisted.contains("sk-first-secret"));
    assert!(!persisted.contains("sk-second-secret"));

    let (edited, edited_desc) = upsert_custom_llm(
        &store,
        &presets,
        &catalog,
        &secrets,
        &mut entries,
        SaveCustomLlmInput {
            id: Some(first_cloud.id.clone()),
            name: "Fast Renamed".to_owned(),
            preset_id: first_cloud.preset_id.clone(),
            endpoint: "https://api.example.invalid/v1".to_owned(),
            remote_model: "model-fast-v2".to_owned(),
            api_key: None,
            clear_api_key: false,
            capabilities: vec!["correct".to_owned(), "translate".to_owned()],
        },
    )
    .unwrap();
    assert_eq!(edited.secret_key.as_deref(), Some(first_key.as_str()));
    assert_eq!(edited.preset_id, first_cloud.preset_id);
    let edited_spec = llm_cloud::parse_model_spec(&edited_desc).unwrap();
    assert_eq!(edited_spec.reasoning_effort, None);
    assert_eq!(edited_spec.caps.max_context_tokens, None);
    assert_eq!(secrets.raw(&first_key).as_deref(), Some("sk-first-secret"));

    let (rotated, _) = upsert_custom_llm(
        &store,
        &presets,
        &catalog,
        &secrets,
        &mut entries,
        SaveCustomLlmInput {
            id: Some(first_cloud.id.clone()),
            name: "Fast Renamed".to_owned(),
            preset_id: first_cloud.preset_id.clone(),
            endpoint: "https://api.example.invalid/v1".to_owned(),
            remote_model: "model-fast-v2".to_owned(),
            api_key: Some("sk-rotated".to_owned()),
            clear_api_key: false,
            capabilities: vec!["correct".to_owned()],
        },
    )
    .unwrap();
    assert_eq!(rotated.secret_key.as_deref(), Some(first_key.as_str()));
    assert_eq!(secrets.raw(&first_key).as_deref(), Some("sk-rotated"));

    let (cleared, _) = upsert_custom_llm(
        &store,
        &presets,
        &catalog,
        &secrets,
        &mut entries,
        SaveCustomLlmInput {
            id: Some(first_cloud.id.clone()),
            name: "Fast Cleared".to_owned(),
            preset_id: first_cloud.preset_id.clone(),
            endpoint: "http://localhost:11434/v1".to_owned(),
            remote_model: "local-fast".to_owned(),
            api_key: None,
            clear_api_key: true,
            capabilities: vec!["correct".to_owned()],
        },
    )
    .unwrap();
    assert_eq!(cleared.secret_key, None);
    assert_eq!(secrets.raw(&first_key), None);
    assert_eq!(
        secrets.raw(&second_key).as_deref(),
        Some("sk-second-secret")
    );
}

#[test]
fn upsert_validates_inputs_and_rolls_back_new_secret_on_settings_save_failure() {
    let catalog = shipped_catalog();
    let presets = shipped_presets();
    let store = MemoryStore::default();
    let secrets = MemorySecrets::default();
    let mut entries = Vec::new();

    let err = upsert_custom_llm(
        &store,
        &presets,
        &catalog,
        &secrets,
        &mut entries,
        SaveCustomLlmInput {
            id: None,
            name: "No Caps".to_owned(),
            preset_id: None,
            endpoint: "https://api.example.invalid/v1".to_owned(),
            remote_model: "m".to_owned(),
            api_key: None,
            clear_api_key: false,
            capabilities: Vec::new(),
        },
    )
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Validation);

    let err = upsert_custom_llm(
        &store,
        &presets,
        &catalog,
        &secrets,
        &mut entries,
        SaveCustomLlmInput {
            id: None,
            name: "Bad URL".to_owned(),
            preset_id: None,
            endpoint: "https://user:pass@api.example.invalid/v1".to_owned(),
            remote_model: "m".to_owned(),
            api_key: Some("sk-never".to_owned()),
            clear_api_key: false,
            capabilities: vec!["correct".to_owned()],
        },
    )
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Validation);
    assert!(secrets.values.lock().unwrap().is_empty());

    let err = upsert_custom_llm(
        &store,
        &presets,
        &catalog,
        &secrets,
        &mut entries,
        SaveCustomLlmInput {
            id: None,
            name: "Conflict".to_owned(),
            preset_id: None,
            endpoint: "https://api.example.invalid/v1".to_owned(),
            remote_model: "m".to_owned(),
            api_key: Some("sk-x".to_owned()),
            clear_api_key: true,
            capabilities: vec!["correct".to_owned()],
        },
    )
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Validation);

    store.set_fail_save(true);
    let err = upsert_custom_llm(
        &store,
        &presets,
        &catalog,
        &secrets,
        &mut entries,
        SaveCustomLlmInput {
            id: None,
            name: "Save Fails".to_owned(),
            preset_id: None,
            endpoint: "https://api.example.invalid/v1".to_owned(),
            remote_model: "m".to_owned(),
            api_key: Some("sk-rolled-back".to_owned()),
            clear_api_key: false,
            capabilities: vec!["correct".to_owned()],
        },
    )
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Storage);
    assert!(entries.is_empty());
    assert!(secrets.values.lock().unwrap().is_empty());
}
