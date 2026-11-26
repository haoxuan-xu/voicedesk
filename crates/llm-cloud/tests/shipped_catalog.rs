use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use dictation_types::{
    LlmCapability, ModelDescriptor, ModelId, ModelKind, PlatformTarget, ProviderId,
};
use llm_cloud::{
    ProtocolKind, is_loopback_endpoint, model_facts, normalize_chat_completions_endpoint,
    parse_model_spec,
};
use model_store::ModelCatalog;
use serde::Deserialize;

fn shipped_catalog() -> ModelCatalog {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../model-catalog.json");
    ModelCatalog::load(&path).expect("the shipped catalog is valid")
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShippedProduct {
    app: ShippedApp,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShippedApp {
    llm_presets: Vec<ShippedPreset>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShippedPreset {
    id: String,
    name: String,
    endpoint: String,
    recommended_model: String,
    #[serde(default)]
    max_context_tokens: Option<u32>,
    #[serde(default)]
    reasoning_effort: Option<String>,
    #[serde(default)]
    legacy_model_id: Option<String>,
    #[serde(default)]
    legacy_secret_key: Option<String>,
}

fn shipped_presets() -> Vec<ShippedPreset> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../product.conf.json");
    let raw = fs::read_to_string(&path).expect("product.conf.json is readable");
    let product: ShippedProduct =
        serde_json::from_str(&raw).expect("product.conf.json defines valid app.llmPresets");
    product.app.llm_presets
}

#[test]
fn any_shipped_cloud_llm_catalog_entries_parse_and_support_all_desktop_platforms() {
    let catalog = shipped_catalog();
    let required_platforms = [
        PlatformTarget::MacosArm64,
        PlatformTarget::MacosX64,
        PlatformTarget::WindowsX64,
        PlatformTarget::WindowsArm64,
        PlatformTarget::LinuxX64,
        PlatformTarget::LinuxArm64,
    ];

    let mut secret_keys = BTreeSet::new();
    for entry in catalog.entries() {
        if entry.kind != ModelKind::Llm || !entry.runs_in_cloud {
            continue;
        }
        assert!(!entry.provided_by_system, "{}", entry.id);
        assert!(entry.files.is_empty(), "{}", entry.id);
        for platform in required_platforms {
            assert!(
                entry.supported_platforms.contains(&platform),
                "{}",
                entry.id
            );
        }
        let spec = parse_model_spec(entry)
            .unwrap_or_else(|err| panic!("cloud LLM entry {} failed spec check: {err}", entry.id));
        assert_eq!(spec.protocol, ProtocolKind::ChatCompletionsHttp);
        assert!(!spec.caps.operates_locally, "{}", entry.id);
        assert!(spec.caps.supports_streaming, "{}", entry.id);
        if let Some(key) = spec.secret_key {
            assert!(secret_keys.insert(key), "duplicate secretKey in catalog");
        }
    }
}

#[test]
fn every_shipped_llm_preset_normalizes_and_builds_a_valid_cloud_llm_spec() {
    let presets = shipped_presets();
    assert!(
        presets.len() >= 3,
        "expected at least the migrated presets, got {}",
        presets.len()
    );

    let mut ids = BTreeSet::new();
    let mut legacy_ids = BTreeSet::new();
    let mut legacy_keys = BTreeSet::new();
    let mut loopback_count = 0usize;

    for preset in &presets {
        assert!(!preset.id.trim().is_empty());
        assert!(!preset.name.trim().is_empty());
        assert!(
            ids.insert(preset.id.clone()),
            "duplicate preset id {}",
            preset.id
        );

        let normalized =
            normalize_chat_completions_endpoint(&preset.endpoint).unwrap_or_else(|e| {
                panic!(
                    "preset {} has invalid endpoint {}: {e}",
                    preset.id, preset.endpoint
                )
            });
        assert!(normalized.ends_with("/chat/completions"), "{}", preset.id);
        if is_loopback_endpoint(&normalized) {
            loopback_count += 1;
        } else {
            assert!(normalized.starts_with("https://"), "{}", preset.id);
        }

        let model_name = if preset.recommended_model.trim().is_empty() {
            "sample-local-model"
        } else {
            preset.recommended_model.trim()
        };
        let mut settings = vec![
            (
                model_facts::PROTOCOL.to_owned(),
                model_facts::PROTOCOL_CHAT_COMPLETIONS_HTTP.to_owned(),
            ),
            (model_facts::ENDPOINT.to_owned(), normalized),
            (model_facts::REMOTE_MODEL.to_owned(), model_name.to_owned()),
            (model_facts::SECRET_OPTIONAL.to_owned(), "true".to_owned()),
        ];
        if let Some(tokens) = preset.max_context_tokens {
            assert!(
                tokens > 0,
                "preset {} maxContextTokens must be > 0",
                preset.id
            );
            settings.push((
                model_facts::MAX_CONTEXT_TOKENS.to_owned(),
                tokens.to_string(),
            ));
        }
        if let Some(effort) = preset.reasoning_effort.as_deref() {
            assert!(
                !effort.trim().is_empty(),
                "preset {} reasoningEffort must not be empty",
                preset.id
            );
            settings.push((model_facts::REASONING_EFFORT.to_owned(), effort.to_owned()));
        }
        if let Some(secret_key) = preset.legacy_secret_key.as_deref() {
            let legacy_id = preset
                .legacy_model_id
                .as_deref()
                .expect("preset with legacySecretKey must declare legacyModelId");
            assert!(
                !preset.recommended_model.trim().is_empty(),
                "migrated preset {} must declare recommendedModel",
                preset.id
            );
            assert!(
                preset.reasoning_effort.is_some(),
                "migrated preset {} must preserve reasoningEffort",
                preset.id
            );
            assert!(
                preset.max_context_tokens.is_some(),
                "migrated preset {} must preserve maxContextTokens",
                preset.id
            );
            assert!(legacy_ids.insert(legacy_id.to_owned()));
            assert!(legacy_keys.insert(secret_key.to_owned()));
            settings.push((model_facts::SECRET_KEY.to_owned(), secret_key.to_owned()));
        }

        let descriptor = ModelDescriptor {
            id: ModelId::new(format!("preset-test-{}", preset.id)),
            name: preset.name.clone(),
            kind: ModelKind::Llm,
            engine: ProviderId::new("custom-llm"),
            group: None,
            license: None,
            capabilities: vec![
                LlmCapability::Correct,
                LlmCapability::Translate,
                LlmCapability::Ask,
            ],
            recommended_for: Vec::new(),
            files: Vec::new(),
            provided_by_system: false,
            runs_in_cloud: true,
            named_paths: Vec::new(),
            engine_settings: settings,
            supported_platforms: PlatformTarget::ALL.to_vec(),
            supported_languages: Vec::new(),
        };
        let spec = parse_model_spec(&descriptor)
            .unwrap_or_else(|err| panic!("preset {} failed spec check: {err}", preset.id));
        assert_eq!(spec.protocol, ProtocolKind::ChatCompletionsHttp);
        assert!(spec.secret_optional);
    }

    assert_eq!(legacy_ids.len(), 3, "expected 3 migrated legacy presets");
    assert_eq!(
        legacy_keys.len(),
        3,
        "expected 3 migrated legacy secret keys"
    );
    assert!(
        loopback_count >= 1,
        "expected at least one local model server preset"
    );
}
