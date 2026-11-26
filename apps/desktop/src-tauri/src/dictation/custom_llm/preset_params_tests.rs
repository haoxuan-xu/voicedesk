use serde_json::Value;

use super::tests::{MemorySecrets, MemoryStore, shipped_catalog, shipped_presets};
use super::*;
use crate::LlmPresetConfig;
use crate::dictation::saved_hotkeys::SettingsStore;

#[test]
fn preset_extra_params_apply_only_when_normalized_endpoint_and_model_match_preset() {
    let catalog = shipped_catalog();
    let presets = vec![LlmPresetConfig {
        id: "preset-a".to_owned(),
        name: "Preset A".to_owned(),
        endpoint: "https://api.example.invalid/v1/chat/completions".to_owned(),
        recommended_model: "preset-default-model".to_owned(),
        max_context_tokens: Some(128_000),
        reasoning_effort: Some("low".to_owned()),
        legacy_model_id: None,
        legacy_secret_key: None,
    }];
    let store = MemoryStore::default();
    let secrets = MemorySecrets::default();
    let mut entries = Vec::new();

    let mut save_and_check = |id: Option<String>,
                              preset_id: Option<&str>,
                              endpoint: &str,
                              remote_model: &str,
                              expected_effort: Option<&str>,
                              expected_tokens: Option<u32>|
     -> SavedCustomLlm {
        let (entry, desc) = upsert_custom_llm(
            &store,
            &presets,
            &catalog,
            &secrets,
            &mut entries,
            SaveCustomLlmInput {
                id,
                name: "Preset A".to_owned(),
                preset_id: preset_id.map(ToOwned::to_owned),
                endpoint: endpoint.to_owned(),
                remote_model: remote_model.to_owned(),
                api_key: None,
                clear_api_key: false,
                capabilities: vec!["correct".to_owned()],
            },
        )
        .unwrap();
        assert_eq!(entry.preset_id.as_deref(), preset_id);
        let spec = llm_cloud::parse_model_spec(&desc).unwrap();
        assert_eq!(spec.reasoning_effort.as_deref(), expected_effort);
        assert_eq!(spec.caps.max_context_tokens, expected_tokens);
        let probe_effort = probe::resolve_probe_reasoning_effort(
            &probe::TestLlmConnectionInput {
                endpoint: entry.endpoint.clone(),
                remote_model: entry.remote_model.clone(),
                preset_id: entry.preset_id.clone(),
                api_key: None,
                clear_api_key: false,
                existing_model_id: Some(entry.id.clone()),
            },
            &entries,
            &presets,
        );
        assert_eq!(probe_effort.as_deref(), expected_effort);
        entry
    };

    let default_ep = "https://api.example.invalid/v1/chat/completions";
    let default_model = "preset-default-model";

    let saved = save_and_check(
        None,
        Some("preset-a"),
        default_ep,
        default_model,
        Some("low"),
        Some(128_000),
    );
    let id = Some(saved.id.clone());

    for variant in [
        "https://api.example.invalid/v1",
        "https://api.example.invalid/v1/",
        "HTTPS://API.EXAMPLE.INVALID:443",
        "https://api.example.invalid/v1#section",
    ] {
        save_and_check(
            id.clone(),
            Some("preset-a"),
            variant,
            default_model,
            Some("low"),
            Some(128_000),
        );
    }

    save_and_check(
        id.clone(),
        Some("preset-a"),
        default_ep,
        "non-reasoning-model",
        None,
        None,
    );

    save_and_check(
        id.clone(),
        Some("preset-a"),
        "https://api.example.invalid/v1",
        default_model,
        Some("low"),
        Some(128_000),
    );

    for other_ep in [
        "https://proxy.example.invalid/v1",
        "https://api.example.invalid/v2",
        "http://api.example.invalid/v1",
        "https://api.example.invalid/v1/chat/completions?via=proxy",
    ] {
        save_and_check(
            id.clone(),
            Some("preset-a"),
            other_ep,
            default_model,
            None,
            None,
        );
    }

    save_and_check(
        id.clone(),
        Some("preset-a"),
        "https://proxy.example.invalid/v1",
        "non-reasoning-model",
        None,
        None,
    );
    save_and_check(
        id.clone(),
        Some("preset-a"),
        default_ep,
        "non-reasoning-model",
        None,
        None,
    );
    save_and_check(
        id.clone(),
        Some("preset-a"),
        "https://proxy.example.invalid/v1",
        default_model,
        None,
        None,
    );

    save_and_check(
        id,
        Some("preset-a"),
        default_ep,
        default_model,
        Some("low"),
        Some(128_000),
    );

    save_and_check(None, None, default_ep, default_model, None, None);
}

#[test]
fn stored_entries_with_stale_persisted_preset_fields_ignore_them_when_diverged() {
    let catalog = shipped_catalog();
    let presets = shipped_presets();
    let preset = presets
        .iter()
        .find(|preset| preset.reasoning_effort.is_some())
        .expect("shipped preset with reasoning_effort");
    let secrets = MemorySecrets::default();
    let store = MemoryStore::default();
    store.set(LEGACY_CLOUD_LLM_MIGRATED_KEY, Value::Bool(true));
    store.set(
        CUSTOM_LLMS_KEY,
        serde_json::json!([
            {
                "id": "stale-modified-model",
                "name": "Modified Model",
                "presetId": preset.id,
                "endpoint": preset.endpoint,
                "remoteModel": "non-default-model",
                "maxContextTokens": 999999,
                "reasoningEffort": "none",
                "capabilities": ["correct"]
            },
            {
                "id": "stale-matching-default",
                "name": "Matching Default",
                "presetId": preset.id,
                "endpoint": format!("{}/", preset.endpoint),
                "remoteModel": preset.recommended_model,
                "maxContextTokens": 123,
                "reasoningEffort": "wrong-stale-value",
                "capabilities": ["correct"]
            }
        ]),
    );

    let entries = load_and_migrate_custom_llms(&store, &presets, &catalog, &secrets);
    assert_eq!(entries.len(), 2);
    let descriptors = descriptors_for(&entries, &presets);
    assert_eq!(descriptors.len(), 2);

    let diverged_spec = llm_cloud::parse_model_spec(&descriptors[0]).unwrap();
    assert_eq!(diverged_spec.reasoning_effort, None);
    assert_eq!(diverged_spec.caps.max_context_tokens, None);
    assert_eq!(
        probe::resolve_probe_reasoning_effort(
            &probe::TestLlmConnectionInput {
                endpoint: entries[0].endpoint.clone(),
                remote_model: entries[0].remote_model.clone(),
                preset_id: entries[0].preset_id.clone(),
                api_key: None,
                clear_api_key: false,
                existing_model_id: Some(entries[0].id.clone()),
            },
            &entries,
            &presets,
        ),
        None
    );

    let matching_spec = llm_cloud::parse_model_spec(&descriptors[1]).unwrap();
    assert_eq!(matching_spec.reasoning_effort, preset.reasoning_effort);
    assert_eq!(
        matching_spec.caps.max_context_tokens,
        preset.max_context_tokens
    );
    assert_eq!(
        probe::resolve_probe_reasoning_effort(
            &probe::TestLlmConnectionInput {
                endpoint: entries[1].endpoint.clone(),
                remote_model: entries[1].remote_model.clone(),
                preset_id: entries[1].preset_id.clone(),
                api_key: None,
                clear_api_key: false,
                existing_model_id: Some(entries[1].id.clone()),
            },
            &entries,
            &presets,
        ),
        preset.reasoning_effort
    );
}
