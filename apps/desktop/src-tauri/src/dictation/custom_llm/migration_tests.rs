use serde_json::Value;

use super::tests::{MemorySecrets, MemoryStore, shipped_catalog, shipped_presets};
use super::*;
use crate::LlmPresetConfig;
use crate::dictation::saved_hotkeys::SettingsStore;
use dictation_types::AppError;

#[test]
fn legacy_migration_imports_only_presets_with_saved_keys_once_and_preserves_ids_and_keys() {
    let catalog = shipped_catalog();
    let presets = shipped_presets();
    let legacy_presets: Vec<&LlmPresetConfig> = presets
        .iter()
        .filter(|preset| preset.legacy_secret_key.is_some())
        .collect();
    assert_eq!(legacy_presets.len(), 3);

    let first = legacy_presets[0];
    let third = legacy_presets[2];
    let first_id = first.legacy_model_id.as_deref().unwrap();
    let first_key = first.legacy_secret_key.as_deref().unwrap();
    let third_id = third.legacy_model_id.as_deref().unwrap();
    let third_key = third.legacy_secret_key.as_deref().unwrap();

    let store = MemoryStore::default();
    let secrets = MemorySecrets::default();
    secrets.put(first_key, "sk-legacy-first");
    secrets.put(third_key, "sk-legacy-third");

    let mut entries = load_and_migrate_custom_llms(&store, &presets, &catalog, &secrets);
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].id, first_id);
    assert_eq!(entries[0].name.as_deref(), Some(first.name.as_str()));
    assert_eq!(entries[0].preset_id.as_deref(), Some(first.id.as_str()));
    assert_eq!(entries[0].secret_key.as_deref(), Some(first_key));
    assert_eq!(entries[0].capabilities, ["correct", "translate", "ask"]);
    assert_eq!(entries[1].id, third_id);
    assert_eq!(entries[1].name.as_deref(), Some(third.name.as_str()));
    assert_eq!(entries[1].preset_id.as_deref(), Some(third.id.as_str()));
    assert_eq!(entries[1].secret_key.as_deref(), Some(third_key));
    assert_eq!(
        store.get_value(LEGACY_CLOUD_LLM_MIGRATED_KEY),
        Some(Value::Bool(true))
    );

    let serialized = store.get_value(CUSTOM_LLMS_KEY).unwrap().to_string();
    assert!(!serialized.contains("sk-legacy-first"));
    assert!(!serialized.contains("sk-legacy-third"));
    let descriptors = descriptors_for(&entries, &presets);
    assert_eq!(descriptors.len(), 2);
    let first_spec = llm_cloud::parse_model_spec(&descriptors[0]).unwrap();
    assert_eq!(first_spec.reasoning_effort, first.reasoning_effort);
    assert_eq!(first_spec.caps.max_context_tokens, first.max_context_tokens);
    let third_spec = llm_cloud::parse_model_spec(&descriptors[1]).unwrap();
    assert_eq!(third_spec.reasoning_effort, third.reasoning_effort);
    assert_eq!(third_spec.caps.max_context_tokens, third.max_context_tokens);

    let third_entry = entries[1].clone();
    let (renamed_default, renamed_default_desc) = upsert_custom_llm(
        &store,
        &presets,
        &catalog,
        &secrets,
        &mut entries,
        SaveCustomLlmInput {
            id: Some(third_id.to_owned()),
            name: "Renamed Preset".to_owned(),
            preset_id: third_entry.preset_id.clone(),
            endpoint: third_entry.endpoint.clone(),
            remote_model: third_entry.remote_model.clone(),
            api_key: None,
            clear_api_key: false,
            capabilities: third_entry.capabilities.clone(),
        },
    )
    .unwrap();
    assert_eq!(renamed_default.name.as_deref(), Some("Renamed Preset"));
    assert_eq!(
        renamed_default.preset_id.as_deref(),
        Some(third.id.as_str())
    );
    let renamed_default_spec = llm_cloud::parse_model_spec(&renamed_default_desc).unwrap();
    assert_eq!(
        renamed_default_spec.reasoning_effort,
        third.reasoning_effort
    );
    assert_eq!(
        renamed_default_spec.caps.max_context_tokens,
        third.max_context_tokens
    );

    let (changed_model, changed_model_desc) = upsert_custom_llm(
        &store,
        &presets,
        &catalog,
        &secrets,
        &mut entries,
        SaveCustomLlmInput {
            id: Some(third_id.to_owned()),
            name: "Renamed Preset".to_owned(),
            preset_id: third_entry.preset_id.clone(),
            endpoint: third_entry.endpoint.clone(),
            remote_model: "upgraded-model".to_owned(),
            api_key: None,
            clear_api_key: false,
            capabilities: third_entry.capabilities.clone(),
        },
    )
    .unwrap();
    assert_eq!(changed_model.preset_id.as_deref(), Some(third.id.as_str()));
    let changed_model_spec = llm_cloud::parse_model_spec(&changed_model_desc).unwrap();
    assert_eq!(changed_model_spec.reasoning_effort, None);
    assert_eq!(changed_model_spec.caps.max_context_tokens, None);
    assert_eq!(
        probe::resolve_probe_reasoning_effort(
            &probe::TestLlmConnectionInput {
                endpoint: changed_model.endpoint.clone(),
                remote_model: changed_model.remote_model.clone(),
                preset_id: changed_model.preset_id.clone(),
                api_key: None,
                clear_api_key: false,
                existing_model_id: Some(changed_model.id.clone()),
            },
            &entries,
            &presets,
        ),
        None
    );

    let (changed_endpoint, changed_endpoint_desc) = upsert_custom_llm(
        &store,
        &presets,
        &catalog,
        &secrets,
        &mut entries,
        SaveCustomLlmInput {
            id: Some(third_id.to_owned()),
            name: "Renamed Preset".to_owned(),
            preset_id: third_entry.preset_id.clone(),
            endpoint: "https://proxy.example.invalid/v1".to_owned(),
            remote_model: third.recommended_model.clone(),
            api_key: None,
            clear_api_key: false,
            capabilities: third_entry.capabilities.clone(),
        },
    )
    .unwrap();
    assert_eq!(
        changed_endpoint.preset_id.as_deref(),
        Some(third.id.as_str())
    );
    let changed_endpoint_spec = llm_cloud::parse_model_spec(&changed_endpoint_desc).unwrap();
    assert_eq!(changed_endpoint_spec.reasoning_effort, None);
    assert_eq!(changed_endpoint_spec.caps.max_context_tokens, None);
    assert_eq!(
        probe::resolve_probe_reasoning_effort(
            &probe::TestLlmConnectionInput {
                endpoint: changed_endpoint.endpoint.clone(),
                remote_model: changed_endpoint.remote_model.clone(),
                preset_id: changed_endpoint.preset_id.clone(),
                api_key: None,
                clear_api_key: false,
                existing_model_id: Some(changed_endpoint.id.clone()),
            },
            &entries,
            &presets,
        ),
        None
    );

    let (restored, restored_desc) = upsert_custom_llm(
        &store,
        &presets,
        &catalog,
        &secrets,
        &mut entries,
        SaveCustomLlmInput {
            id: Some(third_id.to_owned()),
            name: "Renamed Preset".to_owned(),
            preset_id: third_entry.preset_id,
            endpoint: third_entry.endpoint,
            remote_model: third_entry.remote_model,
            api_key: None,
            clear_api_key: false,
            capabilities: third_entry.capabilities,
        },
    )
    .unwrap();
    assert_eq!(restored.preset_id.as_deref(), Some(third.id.as_str()));
    let restored_spec = llm_cloud::parse_model_spec(&restored_desc).unwrap();
    assert_eq!(restored_spec.reasoning_effort, third.reasoning_effort);
    assert_eq!(
        restored_spec.caps.max_context_tokens,
        third.max_context_tokens
    );
    assert_eq!(
        probe::resolve_probe_reasoning_effort(
            &probe::TestLlmConnectionInput {
                endpoint: restored.endpoint.clone(),
                remote_model: restored.remote_model.clone(),
                preset_id: restored.preset_id.clone(),
                api_key: None,
                clear_api_key: false,
                existing_model_id: Some(restored.id.clone()),
            },
            &entries,
            &presets,
        ),
        third.reasoning_effort
    );

    let mut unloaded = Vec::new();
    let deleted = delete_custom_llm(
        &store,
        &catalog,
        &secrets,
        &mut entries,
        first_id,
        |model_id| unloaded.push(model_id.as_str().to_owned()),
    )
    .unwrap();
    assert!(deleted);
    assert_eq!(unloaded, [first_id]);
    assert_eq!(secrets.raw(first_key), None);
    assert_eq!(secrets.raw(third_key).as_deref(), Some("sk-legacy-third"));

    let reloaded = load_and_migrate_custom_llms(&store, &presets, &catalog, &secrets);
    assert_eq!(reloaded.len(), 1);
    assert_eq!(reloaded[0].id, third_id);
    let reloaded_descriptors = descriptors_for(&reloaded, &presets);
    assert_eq!(reloaded_descriptors.len(), 1);
    let reloaded_spec = llm_cloud::parse_model_spec(&reloaded_descriptors[0]).unwrap();
    assert_eq!(reloaded_spec.reasoning_effort, third.reasoning_effort);
    assert_eq!(
        reloaded_spec.caps.max_context_tokens,
        third.max_context_tokens
    );
}

#[test]
fn legacy_migration_retries_after_secret_store_error_and_creates_nothing_when_no_keys_exist() {
    let catalog = shipped_catalog();
    let presets = shipped_presets();
    let first = presets
        .iter()
        .find(|preset| preset.legacy_secret_key.is_some())
        .unwrap();
    let first_key = first.legacy_secret_key.as_deref().unwrap();

    let store = MemoryStore::default();
    let secrets = MemorySecrets::default();
    secrets.put(first_key, "sk-locked");
    secrets.set_error(Some(AppError::secret("keychain locked")));

    let initial = load_and_migrate_custom_llms(&store, &presets, &catalog, &secrets);
    assert!(initial.is_empty());
    assert_eq!(store.get_value(LEGACY_CLOUD_LLM_MIGRATED_KEY), None);

    secrets.set_error(None);
    let retried = load_and_migrate_custom_llms(&store, &presets, &catalog, &secrets);
    assert_eq!(retried.len(), 1);
    assert_eq!(
        store.get_value(LEGACY_CLOUD_LLM_MIGRATED_KEY),
        Some(Value::Bool(true))
    );

    let fresh_store = MemoryStore::default();
    let empty_secrets = MemorySecrets::default();
    let fresh = load_and_migrate_custom_llms(&fresh_store, &presets, &catalog, &empty_secrets);
    assert!(fresh.is_empty());
    assert_eq!(
        fresh_store.get_value(LEGACY_CLOUD_LLM_MIGRATED_KEY),
        Some(Value::Bool(true))
    );
    assert_eq!(fresh_store.get_value(CUSTOM_LLMS_KEY), None);
}

#[test]
fn corrupted_settings_or_persistence_errors_during_migration_never_block_loading() {
    let catalog = shipped_catalog();
    let presets = shipped_presets();
    let secrets = MemorySecrets::default();

    let bad_shape = MemoryStore::default();
    bad_shape.set(CUSTOM_LLMS_KEY, serde_json::json!({"broken": true}));
    let loaded = load_and_migrate_custom_llms(&bad_shape, &presets, &catalog, &secrets);
    assert!(loaded.is_empty());

    let mixed = MemoryStore::default();
    mixed.set(LEGACY_CLOUD_LLM_MIGRATED_KEY, Value::Bool(true));
    mixed.set(
        CUSTOM_LLMS_KEY,
        serde_json::json!([
            "not-an-object",
            {
                "id": "broken-url",
                "name": "Broken",
                "endpoint": "ftp://invalid",
                "remoteModel": "m",
                "capabilities": ["correct"]
            },
            {
                "id": "valid-local",
                "name": "Valid Local",
                "endpoint": "http://localhost:11434/v1",
                "remoteModel": "local-model",
                "capabilities": ["correct", "translate", "ask"]
            }
        ]),
    );
    let entries = load_and_migrate_custom_llms(&mixed, &presets, &catalog, &secrets);
    assert_eq!(entries.len(), 2);
    let descriptors = descriptors_for(&entries, &presets);
    assert_eq!(descriptors.len(), 1);
    assert_eq!(descriptors[0].id.as_str(), "valid-local");

    let failing_store = MemoryStore::default();
    failing_store.set_fail_save(true);
    let first_key = presets
        .iter()
        .find_map(|preset| preset.legacy_secret_key.as_deref())
        .unwrap();
    secrets.put(first_key, "sk-migrate-save-fail");
    let migrated = load_and_migrate_custom_llms(&failing_store, &presets, &catalog, &secrets);
    assert_eq!(migrated.len(), 1);
}
