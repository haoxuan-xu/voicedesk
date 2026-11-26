use dictation_types::{ModelDescriptor, ModelFile, ModelKind, PlatformTarget};
use serde_json::json;

use super::*;

fn descriptor() -> ModelDescriptor {
    ModelDescriptor {
        id: ModelId::new("system-llm"),
        name: "System Language Model".to_owned(),
        kind: ModelKind::Llm,
        engine: ProviderId::new("system-llm"),
        group: None,
        license: None,
        capabilities: vec![
            LlmCapability::Correct,
            LlmCapability::Translate,
            LlmCapability::Ask,
        ],
        recommended_for: Vec::new(),
        files: Vec::new(),
        provided_by_system: true,
        runs_in_cloud: false,
        named_paths: Vec::new(),
        engine_settings: Vec::new(),
        supported_platforms: vec![PlatformTarget::MacosArm64],
        supported_languages: Vec::new(),
    }
}

fn cloud_descriptor() -> ModelDescriptor {
    ModelDescriptor {
        id: ModelId::new("cloud-llm"),
        name: "Cloud Language Model".to_owned(),
        kind: ModelKind::Llm,
        engine: ProviderId::new("cloud-provider"),
        group: None,
        license: None,
        capabilities: vec![LlmCapability::Correct, LlmCapability::Translate],
        recommended_for: Vec::new(),
        files: Vec::new(),
        provided_by_system: false,
        runs_in_cloud: true,
        named_paths: Vec::new(),
        engine_settings: vec![(SECRET_KEY.to_owned(), "cloud.api_key".to_owned())],
        supported_platforms: vec![PlatformTarget::MacosArm64, PlatformTarget::LinuxX64],
        supported_languages: Vec::new(),
    }
}

const SAMPLE_SHA256: &str = "2689367b205c16ce32ed4200942b8b8b1e262dfc70d9bc9fbc77c49699a4f1df";

fn downloadable_descriptor() -> ModelDescriptor {
    ModelDescriptor {
        id: ModelId::new("local-mt"),
        name: "Local Translator".to_owned(),
        kind: ModelKind::Llm,
        engine: ProviderId::new("llama-cpp"),
        group: None,
        license: Some("Apache-2.0".to_owned()),
        capabilities: vec![LlmCapability::Translate],
        recommended_for: vec![LlmCapability::Translate],
        files: vec![ModelFile {
            path: "weights.gguf".to_owned(),
            size_bytes: 2,
            sha256: SAMPLE_SHA256.to_owned(),
            download_urls: vec!["https://example.invalid/weights.gguf".to_owned()],
            unpack: None,
        }],
        provided_by_system: false,
        runs_in_cloud: false,
        named_paths: vec![("model".to_owned(), "weights.gguf".to_owned())],
        engine_settings: Vec::new(),
        supported_platforms: vec![PlatformTarget::MacosArm64, PlatformTarget::LinuxX64],
        supported_languages: Vec::new(),
    }
}

#[test]
fn llm_model_view_serializes_available_entry() {
    let item = LlmModelAvailability {
        descriptor: descriptor(),
        availability: LlmAvailability::Available,
    };
    assert_eq!(
        serde_json::to_value(LlmModelView::from_availability(&item, None)).unwrap(),
        json!({
            "id": "system-llm",
            "name": "System Language Model",
            "customName": null,
            "engine": "system-llm",
            "providedBySystem": true,
            "runsInCloud": false,
            "custom": false,
            "presetId": null,
            "endpoint": null,
            "remoteModel": null,
            "secretKey": null,
            "hasSecret": false,
            "isLocalService": false,
            "sizeBytes": 0,
            "files": [],
            "state": "installed",
            "downloadedBytes": 0,
            "license": null,
            "capabilities": ["correct", "translate", "ask"],
            "recommendedFor": [],
            "available": true,
            "unavailableReason": null,
        })
    );
}

#[test]
fn llm_model_view_serializes_unavailable_reason_kind_without_diagnostic_detail() {
    let item = LlmModelAvailability {
        descriptor: descriptor(),
        availability: LlmAvailability::Unavailable {
            kind: LlmUnavailableKind::UnsupportedHardware,
            detail: Some("internal English log message".to_owned()),
        },
    };
    let value = serde_json::to_value(LlmModelView::from_availability(&item, None)).unwrap();
    assert_eq!(value["available"], json!(false));
    assert_eq!(value["unavailableReason"], json!("unsupportedHardware"));
}

#[test]
fn llm_model_view_serializes_cloud_secret_key_and_missing_secret_reason() {
    let missing = LlmModelAvailability {
        descriptor: cloud_descriptor(),
        availability: LlmAvailability::Unavailable {
            kind: LlmUnavailableKind::SecretMissing,
            detail: Some("missing credential".to_owned()),
        },
    };
    let missing_json = serde_json::to_value(LlmModelView::from_availability(
        &missing,
        Some(&ModelInstallState::NeedsSecret),
    ))
    .unwrap();
    assert_eq!(missing_json["secretKey"], json!("cloud.api_key"));
    assert_eq!(missing_json["hasSecret"], json!(false));
    assert_eq!(missing_json["state"], json!("needsSecret"));
    assert_eq!(missing_json["unavailableReason"], json!("secretMissing"));

    let ready = LlmModelAvailability {
        descriptor: cloud_descriptor(),
        availability: LlmAvailability::Available,
    };
    let ready_json = serde_json::to_value(LlmModelView::from_availability(
        &ready,
        Some(&ModelInstallState::Installed {
            local_path: String::new(),
            loaded_in_memory: false,
        }),
    ))
    .unwrap();
    assert_eq!(ready_json["hasSecret"], json!(true));
    assert_eq!(ready_json["state"], json!("installed"));
    assert_eq!(ready_json["available"], json!(true));
}

#[test]
fn llm_model_view_serializes_downloadable_local_llm_metadata_and_states() {
    let not_installed = LlmModelAvailability {
        descriptor: downloadable_descriptor(),
        availability: LlmAvailability::Unavailable {
            kind: LlmUnavailableKind::ModelNotReady,
            detail: Some("not installed".to_owned()),
        },
    };
    let view = serde_json::to_value(LlmModelView::from_availability(
        &not_installed,
        Some(&ModelInstallState::NotInstalled),
    ))
    .unwrap();
    assert_eq!(view["custom"], json!(false));
    assert_eq!(view["sizeBytes"], json!(2));
    assert_eq!(view["files"], json!(["weights.gguf"]));
    assert_eq!(view["license"], json!("Apache-2.0"));
    assert_eq!(view["capabilities"], json!(["translate"]));
    assert_eq!(view["recommendedFor"], json!(["translate"]));
    assert_eq!(view["state"], json!("notInstalled"));

    let paused = serde_json::to_value(LlmModelView::from_availability(
        &not_installed,
        Some(&ModelInstallState::Paused {
            downloaded_bytes: 1,
            total_bytes: 2,
        }),
    ))
    .unwrap();
    assert_eq!(paused["state"], json!("paused"));
    assert_eq!(paused["downloadedBytes"], json!(1));
}

#[test]
fn llm_model_view_serializes_custom_local_service_and_cloud_entries() {
    let presets = crate::app_config().llm_presets;
    let local_saved = SavedCustomLlm {
        id: "custom-local".to_owned(),
        name: None,
        preset_id: Some("local-preset".to_owned()),
        endpoint: "http://localhost:11434/v1".to_owned(),
        remote_model: "local-qwen".to_owned(),
        secret_key: None,
        capabilities: vec![
            "correct".to_owned(),
            "translate".to_owned(),
            "ask".to_owned(),
        ],
    };
    let local_desc = local_saved.to_descriptor(&presets).unwrap();
    let local_view = serde_json::to_value(LlmModelView::from_custom(
        &local_saved,
        &local_desc,
        &LlmAvailability::Available,
    ))
    .unwrap();
    assert_eq!(local_view["name"], json!("local-qwen"));
    assert_eq!(local_view["customName"], json!(null));
    assert_eq!(local_view["custom"], json!(true));
    assert_eq!(local_view["isLocalService"], json!(true));
    assert_eq!(local_view["hasSecret"], json!(false));
    assert_eq!(local_view["endpoint"], json!("http://localhost:11434/v1"));
    assert_eq!(local_view["remoteModel"], json!("local-qwen"));
    assert_eq!(
        local_view["capabilities"],
        json!(["correct", "translate", "ask"])
    );
    assert_eq!(local_view["available"], json!(true));

    let cloud_saved = SavedCustomLlm {
        id: "custom-cloud".to_owned(),
        name: Some("Remote Endpoint".to_owned()),
        preset_id: Some("provider-a".to_owned()),
        endpoint: "https://api.example.invalid/v1".to_owned(),
        remote_model: "chat-strong".to_owned(),
        secret_key: Some("custom_llm.custom-cloud.api_key".to_owned()),
        capabilities: vec!["translate".to_owned()],
    };
    let cloud_desc = cloud_saved.to_descriptor(&presets).unwrap();
    let cloud_view = serde_json::to_value(LlmModelView::from_custom(
        &cloud_saved,
        &cloud_desc,
        &LlmAvailability::Available,
    ))
    .unwrap();
    assert_eq!(cloud_view["name"], json!("Remote Endpoint"));
    assert_eq!(cloud_view["customName"], json!("Remote Endpoint"));
    assert_eq!(cloud_view["custom"], json!(true));
    assert_eq!(cloud_view["isLocalService"], json!(false));
    assert_eq!(cloud_view["hasSecret"], json!(true));
    assert_eq!(cloud_view["state"], json!("installed"));
}

#[test]
fn system_translation_pair_view_serializes_every_status() {
    let items = vec![
        LanguagePairStatusItem {
            source_language: "ja".to_owned(),
            target_language: "en".to_owned(),
            status: LanguagePairStatus::Installed,
        },
        LanguagePairStatusItem {
            source_language: "zh".to_owned(),
            target_language: "en".to_owned(),
            status: LanguagePairStatus::NotInstalled,
        },
        LanguagePairStatusItem {
            source_language: "en".to_owned(),
            target_language: "en".to_owned(),
            status: LanguagePairStatus::SameLanguage,
        },
        LanguagePairStatusItem {
            source_language: "fi".to_owned(),
            target_language: "en".to_owned(),
            status: LanguagePairStatus::Unsupported,
        },
    ];
    let views: Vec<SystemTranslationPairView> = items.into_iter().map(Into::into).collect();
    assert_eq!(
        serde_json::to_value(views).unwrap(),
        json!([
            { "sourceLanguage": "ja", "targetLanguage": "en", "status": "installed" },
            { "sourceLanguage": "zh", "targetLanguage": "en", "status": "notInstalled" },
            { "sourceLanguage": "en", "targetLanguage": "en", "status": "sameLanguage" },
            { "sourceLanguage": "fi", "targetLanguage": "en", "status": "unsupported" },
        ])
    );
}

#[test]
fn routine_catalog_unavailability_kinds_are_not_treated_as_warnings() {
    for expected in [
        LlmUnavailableKind::ModelNotReady,
        LlmUnavailableKind::UnsupportedHardware,
        LlmUnavailableKind::UnsupportedOsVersion,
        LlmUnavailableKind::SystemTranslationUnsupportedOsVersion,
        LlmUnavailableKind::FeatureDisabled,
        LlmUnavailableKind::SecretMissing,
    ] {
        assert!(is_expected_unavailability(expected), "{expected:?}");
    }
    for anomalous in [LlmUnavailableKind::HelperMissing, LlmUnavailableKind::Other] {
        assert!(!is_expected_unavailability(anomalous), "{anomalous:?}");
    }
}
