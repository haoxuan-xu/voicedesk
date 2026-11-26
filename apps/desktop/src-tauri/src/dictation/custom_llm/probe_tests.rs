use std::sync::Arc;

use dictation_types::SecretString;
use llm_cloud::{ConnectionTestFailure, ConnectionTestOutcome};
use serde_json::json;

use super::*;
use crate::dictation::custom_llm::tests::MemorySecrets;

#[test]
fn resolve_probe_credential_and_reasoning_effort_match_saved_entry_and_preset() {
    let secrets = MemorySecrets::default();
    secrets.put("legacy.api_key", "sk-stored");
    let presets = crate::app_config().llm_presets;
    let preset_with_effort = presets
        .iter()
        .find(|preset| preset.reasoning_effort.is_some())
        .unwrap();
    let entries = vec![SavedCustomLlm {
        id: "legacy-entry".to_owned(),
        name: Some("Legacy".to_owned()),
        preset_id: Some(preset_with_effort.id.clone()),
        endpoint: preset_with_effort.endpoint.clone(),
        remote_model: preset_with_effort.recommended_model.clone(),
        secret_key: Some("legacy.api_key".to_owned()),
        capabilities: vec!["correct".to_owned()],
    }];

    let existing_input = TestLlmConnectionInput {
        endpoint: preset_with_effort.endpoint.clone(),
        remote_model: preset_with_effort.recommended_model.clone(),
        preset_id: None,
        api_key: None,
        clear_api_key: false,
        existing_model_id: Some("legacy-entry".to_owned()),
    };
    let loaded = resolve_probe_credential(&existing_input, &entries, &secrets).unwrap();
    assert_eq!(
        loaded.as_ref().map(SecretString::expose_secret),
        Some("sk-stored")
    );
    assert_eq!(
        resolve_probe_reasoning_effort(&existing_input, &entries, &presets),
        preset_with_effort.reasoning_effort
    );

    let from_preset = TestLlmConnectionInput {
        endpoint: preset_with_effort.endpoint.clone(),
        remote_model: preset_with_effort.recommended_model.clone(),
        preset_id: Some(preset_with_effort.id.clone()),
        api_key: Some(" sk-override ".to_owned()),
        clear_api_key: false,
        existing_model_id: None,
    };
    assert_eq!(
        resolve_probe_credential(&from_preset, &entries, &secrets)
            .unwrap()
            .as_ref()
            .map(SecretString::expose_secret),
        Some("sk-override")
    );
    assert_eq!(
        resolve_probe_reasoning_effort(&from_preset, &entries, &presets),
        preset_with_effort.reasoning_effort
    );

    let from_preset_other_model = TestLlmConnectionInput {
        remote_model: "other-model".to_owned(),
        ..from_preset.clone()
    };
    assert_eq!(
        resolve_probe_reasoning_effort(&from_preset_other_model, &entries, &presets),
        None
    );

    let from_preset_other_endpoint = TestLlmConnectionInput {
        endpoint: "https://proxy.example.invalid/v1".to_owned(),
        ..from_preset
    };
    assert_eq!(
        resolve_probe_reasoning_effort(&from_preset_other_endpoint, &entries, &presets),
        None
    );

    let pure_custom = TestLlmConnectionInput {
        endpoint: preset_with_effort.endpoint.clone(),
        remote_model: preset_with_effort.recommended_model.clone(),
        preset_id: None,
        api_key: None,
        clear_api_key: true,
        existing_model_id: None,
    };
    assert_eq!(
        resolve_probe_credential(&pure_custom, &entries, &secrets).unwrap(),
        None
    );
    assert_eq!(
        resolve_probe_reasoning_effort(&pure_custom, &entries, &presets),
        None
    );
}

#[test]
fn resolve_probe_reasoning_effort_reflects_unsaved_edits_before_saving() {
    let presets = vec![LlmPresetConfig {
        id: "preset-a".to_owned(),
        name: "Preset A".to_owned(),
        endpoint: "https://api.example.invalid/v1/chat/completions".to_owned(),
        recommended_model: "preset-default-model".to_owned(),
        max_context_tokens: Some(64_000),
        reasoning_effort: Some("none".to_owned()),
        legacy_model_id: None,
        legacy_secret_key: None,
    }];
    let entries = vec![
        SavedCustomLlm {
            id: "saved-default".to_owned(),
            name: Some("Preset A".to_owned()),
            preset_id: Some("preset-a".to_owned()),
            endpoint: "https://api.example.invalid/v1/chat/completions".to_owned(),
            remote_model: "preset-default-model".to_owned(),
            secret_key: None,
            capabilities: vec!["correct".to_owned()],
        },
        SavedCustomLlm {
            id: "saved-modified".to_owned(),
            name: Some("Preset A Modified".to_owned()),
            preset_id: Some("preset-a".to_owned()),
            endpoint: "https://proxy.example.invalid/v1".to_owned(),
            remote_model: "custom-model".to_owned(),
            secret_key: None,
            capabilities: vec!["correct".to_owned()],
        },
    ];

    let edited_model_probe = TestLlmConnectionInput {
        endpoint: "https://api.example.invalid/v1/chat/completions".to_owned(),
        remote_model: "other-model".to_owned(),
        preset_id: Some("preset-a".to_owned()),
        api_key: None,
        clear_api_key: false,
        existing_model_id: Some("saved-default".to_owned()),
    };
    assert_eq!(
        resolve_probe_reasoning_effort(&edited_model_probe, &entries, &presets),
        None
    );

    let edited_endpoint_probe = TestLlmConnectionInput {
        endpoint: "https://proxy.example.invalid/v1".to_owned(),
        remote_model: "preset-default-model".to_owned(),
        preset_id: Some("preset-a".to_owned()),
        api_key: None,
        clear_api_key: false,
        existing_model_id: Some("saved-default".to_owned()),
    };
    assert_eq!(
        resolve_probe_reasoning_effort(&edited_endpoint_probe, &entries, &presets),
        None
    );

    let restored_probe = TestLlmConnectionInput {
        endpoint: "https://api.example.invalid/v1".to_owned(),
        remote_model: "preset-default-model".to_owned(),
        preset_id: None,
        api_key: None,
        clear_api_key: false,
        existing_model_id: Some("saved-modified".to_owned()),
    };
    assert_eq!(
        resolve_probe_reasoning_effort(&restored_probe, &entries, &presets).as_deref(),
        Some("none")
    );
}

#[test]
fn connection_test_view_serializes_ok_and_every_failure_reason() {
    let ok = LlmConnectionTestView::from_outcome(ConnectionTestOutcome::Ok {
        endpoint: "http://localhost:11434/v1/chat/completions".to_owned(),
        latency_ms: 42,
    });
    assert_eq!(
        serde_json::to_value(&ok).unwrap(),
        json!({
            "ok": true,
            "normalizedEndpoint": "http://localhost:11434/v1/chat/completions",
            "latencyMs": 42,
            "failureReason": null,
            "serviceMessage": null,
        })
    );

    let failures = [
        (ConnectionTestFailure::InvalidEndpoint, "invalidEndpoint"),
        (ConnectionTestFailure::Unreachable, "unreachable"),
        (ConnectionTestFailure::Timeout, "timeout"),
        (
            ConnectionTestFailure::AuthenticationFailed,
            "authenticationFailed",
        ),
        (ConnectionTestFailure::ModelNotFound, "modelNotFound"),
        (ConnectionTestFailure::RateLimited, "rateLimited"),
        (ConnectionTestFailure::ServiceError, "serviceError"),
        (ConnectionTestFailure::Cancelled, "cancelled"),
    ];
    for (kind, expected) in failures {
        let view = LlmConnectionTestView::from_outcome(ConnectionTestOutcome::Err {
            kind,
            detail: "internal english detail".to_owned(),
            server_message: Some("Unsupported parameter: reasoning_effort".to_owned()),
        });
        let value = serde_json::to_value(&view).unwrap();
        assert_eq!(value["ok"], json!(false));
        assert_eq!(value["failureReason"], json!(expected));
        assert!(!value.to_string().contains("internal english detail"));
        if kind == ConnectionTestFailure::ServiceError {
            assert_eq!(
                value["serviceMessage"],
                json!("Unsupported parameter: reasoning_effort")
            );
        } else {
            assert_eq!(value["serviceMessage"], json!(null));
        }
    }
}

#[test]
fn probe_slot_cancels_previous_and_active_probes_and_clears_only_matching_guard() {
    let slot = Arc::new(ProbeSlot::default());
    let first = slot.start();
    assert!(!first.token().is_cancelled());

    let second = slot.start();
    assert!(first.token().is_cancelled());
    assert!(!second.token().is_cancelled());

    drop(first);
    assert!(!second.token().is_cancelled());

    slot.cancel();
    assert!(second.token().is_cancelled());
}

#[test]
fn every_connection_test_failure_reason_has_words_in_every_language() {
    let locales = [
        include_str!("../../../../src/i18n/locales/en.json"),
        include_str!("../../../../src/i18n/locales/zh-CN.json"),
        include_str!("../../../../src/i18n/locales/zh-TW.json"),
    ];
    let kinds = [
        ConnectionTestFailure::InvalidEndpoint,
        ConnectionTestFailure::Unreachable,
        ConnectionTestFailure::Timeout,
        ConnectionTestFailure::AuthenticationFailed,
        ConnectionTestFailure::ModelNotFound,
        ConnectionTestFailure::RateLimited,
        ConnectionTestFailure::ServiceError,
        ConnectionTestFailure::Cancelled,
    ];
    for kind in &kinds {
        match kind {
            ConnectionTestFailure::InvalidEndpoint
            | ConnectionTestFailure::Unreachable
            | ConnectionTestFailure::Timeout
            | ConnectionTestFailure::AuthenticationFailed
            | ConnectionTestFailure::ModelNotFound
            | ConnectionTestFailure::RateLimited
            | ConnectionTestFailure::ServiceError
            | ConnectionTestFailure::Cancelled => {}
        }
    }
    for locale in locales {
        let words: serde_json::Value =
            serde_json::from_str(locale).expect("locale file is valid JSON");
        let errors = &words["settings"]["models"]["llm"]["custom"]["testErrors"];
        for kind in kinds {
            let reason = connection_failure_reason(kind);
            assert!(
                errors[reason]
                    .as_str()
                    .is_some_and(|text| !text.trim().is_empty()),
                "missing testErrors text for '{reason}'"
            );
        }
        assert!(
            errors["serviceErrorWithDetail"]
                .as_str()
                .is_some_and(|text| text.contains("{{detail}}")),
            "missing testErrors.serviceErrorWithDetail with detail placeholder"
        );
    }
}
