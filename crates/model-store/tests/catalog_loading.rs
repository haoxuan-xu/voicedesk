mod support;

use std::path::PathBuf;

use dictation_types::{ArchiveFormat, Language, LlmCapability, ModelKind, PlatformTarget};
use model_store::{ModelCatalog, current_platform};
use serde_json::{Value, json};
use support::{catalog_json, id};

fn shipped_catalog_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../model-catalog.json")
}

fn entry(id: &str, platforms: &[&str]) -> Value {
    json!({
        "id": id,
        "name": format!("Name of {id}"),
        "kind": "asr",
        "engine": "engine-a",
        "group": "fast",
        "providedBySystem": false,
        "platforms": platforms,
        "languages": ["de", "pt-BR", "zh-Hant"],
        "files": [{
            "path": "weights/model.bin",
            "sizeBytes": 42,
            "sha256": "ab".repeat(32),
            "downloadUrls": ["https://example.invalid/a", "https://mirror.example.invalid/a"],
            "unpack": null
        }]
    })
}

#[test]
fn a_valid_catalog_loads_and_keeps_the_order_of_the_file() {
    let mut archive = entry("zeta", &["linux-x64"]);
    archive["files"][0]["unpack"] = json!("tar.bz2");
    archive["kind"] = json!("vad");
    let mut system = entry("alpha", &["macos-arm64"]);
    system["providedBySystem"] = json!(true);
    system["files"] = json!([]);
    system["kind"] = json!("llm");
    system["group"] = Value::Null;
    system["license"] = json!("Apache-2.0");
    system["capabilities"] = json!(["correct", "translate"]);
    system["recommendedFor"] = json!(["correct"]);
    let mut diarization = entry("diarizer", &["macos-arm64"]);
    diarization["kind"] = json!("diarization");
    diarization["languages"] = json!([]);
    let mut cloud = entry("cloud-asr", &["macos-arm64", "windows-x64", "linux-x64"]);
    cloud["runsInCloud"] = json!(true);
    cloud["files"] = json!([]);
    let text = catalog_json(vec![
        archive,
        system,
        diarization,
        cloud,
        entry("middle", &["windows-x64"]),
    ]);

    let catalog = ModelCatalog::from_json(&text).expect("valid catalog");
    let ids: Vec<&str> = catalog.entries().iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids, ["zeta", "alpha", "diarizer", "cloud-asr", "middle"]);

    let zeta = &catalog.entries()[0];
    assert_eq!(zeta.kind, ModelKind::Vad);
    assert_eq!(zeta.name, "Name of zeta");
    assert_eq!(zeta.engine.as_str(), "engine-a");
    assert_eq!(zeta.group.as_deref(), Some("fast"));
    assert_eq!(zeta.supported_platforms, [PlatformTarget::LinuxX64]);
    assert_eq!(
        zeta.supported_languages,
        [
            Language::parse("de").unwrap(),
            Language::parse("pt-BR").unwrap(),
            Language::parse("zh-Hant").unwrap()
        ]
    );
    let file = &zeta.files[0];
    assert_eq!(file.path, "weights/model.bin");
    assert_eq!(file.size_bytes, 42);
    assert_eq!(file.sha256, "ab".repeat(32));
    assert_eq!(file.download_urls.len(), 2);
    assert_eq!(file.unpack, Some(ArchiveFormat::TarBz2));

    let alpha = &catalog.entries()[1];
    assert!(alpha.provided_by_system);
    assert!(!alpha.runs_in_cloud);
    assert!(alpha.files.is_empty());
    assert_eq!(alpha.kind, ModelKind::Llm);
    assert_eq!(alpha.group, None);
    assert_eq!(alpha.license.as_deref(), Some("Apache-2.0"));
    assert_eq!(
        alpha.capabilities,
        [LlmCapability::Correct, LlmCapability::Translate]
    );
    assert_eq!(alpha.recommended_for, [LlmCapability::Correct]);

    let diarizer = &catalog.entries()[2];
    assert_eq!(diarizer.kind, ModelKind::Diarization);
    assert!(diarizer.supported_languages.is_empty());

    let cloud_entry = &catalog.entries()[3];
    assert!(cloud_entry.runs_in_cloud);
    assert!(!cloud_entry.provided_by_system);
    assert!(cloud_entry.files.is_empty());
}

#[test]
fn a_catalog_with_no_models_is_empty() {
    let catalog = ModelCatalog::from_json(&catalog_json(Vec::new())).expect("valid");
    assert!(catalog.entries().is_empty());
}

#[test]
fn get_finds_an_entry_by_its_id() {
    let text = catalog_json(vec![
        entry("one", &["linux-x64"]),
        entry("two", &["linux-x64"]),
    ]);
    let catalog = ModelCatalog::from_json(&text).unwrap();
    assert_eq!(catalog.get(&id("two")).unwrap().name, "Name of two");
    assert_eq!(catalog.get(&id("one")).unwrap().name, "Name of one");
    assert!(catalog.get(&id("three")).is_none());
}

#[test]
fn for_platform_returns_only_the_entries_for_that_platform_in_order() {
    let text = catalog_json(vec![
        entry("c", &["linux-x64", "macos-arm64"]),
        entry("a", &["windows-x64"]),
        entry("b", &["macos-arm64"]),
    ]);
    let catalog = ModelCatalog::from_json(&text).unwrap();
    let names = |platform| -> Vec<String> {
        catalog
            .for_platform(platform)
            .iter()
            .map(|e| e.id.to_string())
            .collect()
    };
    assert_eq!(names(PlatformTarget::MacosArm64), ["c", "b"]);
    assert_eq!(names(PlatformTarget::WindowsX64), ["a"]);
    assert_eq!(names(PlatformTarget::LinuxX64), ["c"]);
    assert!(names(PlatformTarget::AndroidArm64).is_empty());
}

#[test]
fn the_shipped_catalog_loads_and_every_entry_is_valid() {
    let catalog = ModelCatalog::load(&shipped_catalog_path()).expect("the shipped catalog loads");
    assert!(
        !catalog.entries().is_empty(),
        "the shipped catalog lists models"
    );
    for entry in catalog.entries() {
        if entry.kind == ModelKind::Llm {
            assert!(
                !entry.capabilities.is_empty(),
                "shipped LLM entry {} must declare at least one capability",
                entry.id
            );
        }
    }

    let hy_q4 = catalog
        .get(&id("hy-mt2-1.8b-q4-k-m"))
        .expect("Hy-MT2 Q4_K_M entry");
    assert_eq!(hy_q4.license.as_deref(), Some("Apache-2.0"));
    assert_eq!(hy_q4.capabilities, [LlmCapability::Translate]);
    assert_eq!(hy_q4.recommended_for, [LlmCapability::Translate]);

    let hy_q8 = catalog
        .get(&id("hy-mt2-1.8b-q8-0"))
        .expect("Hy-MT2 Q8_0 entry");
    assert_eq!(hy_q8.license.as_deref(), Some("Apache-2.0"));
    assert_eq!(hy_q8.capabilities, [LlmCapability::Translate]);
    assert!(hy_q8.recommended_for.is_empty());

    let qwen_2b = catalog
        .get(&id("qwen3.5-2b-q4-k-m"))
        .expect("Qwen3.5 2B Q4_K_M entry");
    assert_eq!(qwen_2b.license.as_deref(), Some("Apache-2.0"));
    assert_eq!(
        qwen_2b.capabilities,
        [
            LlmCapability::Correct,
            LlmCapability::Translate,
            LlmCapability::Ask,
        ]
    );
    assert!(qwen_2b.recommended_for.is_empty());
    assert_eq!(qwen_2b.files.len(), 1);
    assert_eq!(qwen_2b.files[0].path, "Qwen3.5-2B-Q4_K_M.gguf");
    assert_eq!(qwen_2b.files[0].size_bytes, 1_280_835_840);
    assert_eq!(
        qwen_2b.files[0].sha256,
        "aaf42c8b7c3cab2bf3d69c355048d4a0ee9973d48f16c731c0520ee914699223"
    );
    assert_eq!(qwen_2b.files[0].download_urls.len(), 1);
    let qwen_2b_url = &qwen_2b.files[0].download_urls[0];
    assert!(
        qwen_2b_url.starts_with("https://")
            && qwen_2b_url.ends_with(
                "/resolve/f6d5376be1edb4d416d56da11e5397a961aca8ae/Qwen3.5-2B-Q4_K_M.gguf"
            ),
        "unexpected pinned URL: {qwen_2b_url}"
    );

    let qwen = catalog
        .get(&id("qwen3.5-4b-q4-k-m"))
        .expect("Qwen3.5 4B Q4_K_M entry");
    assert_eq!(qwen.license.as_deref(), Some("Apache-2.0"));
    assert_eq!(
        qwen.capabilities,
        [
            LlmCapability::Correct,
            LlmCapability::Translate,
            LlmCapability::Ask,
        ]
    );
    assert_eq!(qwen.recommended_for, [LlmCapability::Correct]);
}

#[test]
fn the_shipped_catalog_names_no_default_model() {
    let text = std::fs::read_to_string(shipped_catalog_path()).unwrap();
    let file: Value = serde_json::from_str(&text).unwrap();
    let top = file.as_object().expect("an object");
    let mut keys: Vec<&String> = top.keys().collect();
    keys.sort();
    assert_eq!(keys, ["cloudAsrProviders", "models"]);
    for model in file["models"].as_array().unwrap() {
        for key in model.as_object().unwrap().keys() {
            assert!(
                !key.to_ascii_lowercase().contains("default"),
                "the entry {} has a '{key}' field",
                model["id"]
            );
        }
    }
    for provider in file["cloudAsrProviders"].as_array().unwrap() {
        for key in provider.as_object().unwrap().keys() {
            assert!(
                !key.to_ascii_lowercase().contains("default"),
                "the provider {} has a '{key}' field",
                provider["id"]
            );
        }
    }
    let mut with_default = file.clone();
    with_default["default"] = json!(file["models"][0]["id"]);
    assert!(ModelCatalog::from_json(&with_default.to_string()).is_err());
}

#[test]
fn loading_a_catalog_file_that_does_not_exist_fails() {
    let missing = support::TempDir::new("catalog").join("missing.json");
    assert!(ModelCatalog::load(&missing).is_err());
}

#[test]
fn the_current_platform_is_the_machine_running_the_tests() {
    let os = match std::env::consts::OS {
        "macos" => Some("macos"),
        "windows" => Some("windows"),
        "linux" => Some("linux"),
        "ios" => Some("ios"),
        "android" => Some("android"),
        _ => None,
    };
    let arch = match std::env::consts::ARCH {
        "aarch64" => Some("arm64"),
        "x86_64" => Some("x64"),
        _ => None,
    };
    let expected = os
        .zip(arch)
        .map(|(os, arch)| format!("{os}-{arch}"))
        .and_then(|name| name.parse::<PlatformTarget>().ok());
    assert_eq!(current_platform(), expected);
    if cfg!(any(
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "x86_64"),
        all(target_os = "windows", target_arch = "x86_64"),
    )) {
        assert!(current_platform().is_some(), "a desktop platform is known");
    }
}

#[test]
fn cloud_asr_providers_load_validate_and_index_legacy_models() {
    let text = json!({
        "models": [entry("local-a", &["macos-arm64"])],
        "cloudAsrProviders": [
            {
                "id": "provider-one",
                "name": "Provider One",
                "protocol": "token-stream-ws",
                "secretKey": "cloud_asr.provider-one.api_key",
                "legacySecretKeys": ["provider_one.api_key"],
                "legacyModels": [
                    {
                        "id": "provider-one-v1",
                        "remoteModel": "rt-v1",
                        "legacySecretKey": "provider_one.api_key"
                    }
                ],
                "endpoint": "wss://one.example.invalid/ws",
                "regions": [],
                "presetModels": ["rt-v1"],
                "engineSettings": {
                    "audioFormat": "pcm_s16le",
                    "sampleRateHz": 16000,
                    "languageMixing": "mixed"
                },
                "platforms": ["macos-arm64", "linux-x64"],
                "languages": ["en", "zh"]
            },
            {
                "id": "provider-two",
                "name": "Provider Two",
                "protocol": "task-duplex-ws",
                "secretKey": "cloud_asr.provider-two.api_key",
                "legacySecretKeys": ["provider_two.east.api_key", "provider_two.west.api_key"],
                "legacyModels": [
                    {
                        "id": "provider-two-east",
                        "remoteModel": "stream-2",
                        "region": "east",
                        "legacySecretKey": "provider_two.east.api_key"
                    }
                ],
                "endpoint": null,
                "regions": [
                    {
                        "id": "east",
                        "name": "East",
                        "localizedNames": { "en": "East", "zh-CN": "东部" },
                        "endpoint": "wss://east.example.invalid/ws",
                        "secretKey": "cloud_asr.provider-two.east.api_key"
                    },
                    {
                        "id": "west",
                        "name": "West",
                        "endpoint": "wss://west.example.invalid/ws"
                    }
                ],
                "presetModels": ["stream-2"],
                "engineSettings": {
                    "audioFormat": "pcm_s16le",
                    "sampleRateHz": 16000,
                    "languageMixing": "mixed"
                },
                "platforms": ["macos-arm64"],
                "languages": ["en"]
            }
        ]
    })
    .to_string();

    let catalog = ModelCatalog::from_json(&text).expect("valid catalog with cloud providers");
    assert_eq!(catalog.cloud_asr_providers().len(), 2);
    assert_eq!(
        catalog
            .cloud_asr_providers_for_platform(PlatformTarget::LinuxX64)
            .len(),
        1
    );
    let (provider, legacy) = catalog
        .find_legacy_cloud_asr("provider-two-east")
        .expect("legacy lookup");
    assert_eq!(provider.id.as_str(), "provider-two");
    assert_eq!(legacy.remote_model, "stream-2");
    assert_eq!(legacy.region.as_deref(), Some("east"));
    assert_eq!(
        provider.secret_key_for_region(Some("east")),
        "cloud_asr.provider-two.east.api_key"
    );
    assert_eq!(
        provider.secret_key_for_region(Some("west")),
        "cloud_asr.provider-two.api_key"
    );

    let dup_provider = json!({
        "models": [],
        "cloudAsrProviders": [
            {
                "id": "dup-a",
                "name": "A",
                "protocol": "token-stream-ws",
                "secretKey": "cloud_asr.a.api_key",
                "endpoint": "wss://a.example.invalid/ws",
                "platforms": ["macos-arm64"],
                "languages": ["en"]
            },
            {
                "id": "DUP-A",
                "name": "A2",
                "protocol": "token-stream-ws",
                "secretKey": "cloud_asr.a2.api_key",
                "endpoint": "wss://a2.example.invalid/ws",
                "platforms": ["macos-arm64"],
                "languages": ["en"]
            }
        ]
    })
    .to_string();
    assert!(ModelCatalog::from_json(&dup_provider).is_err());

    let dup_secret = json!({
        "models": [],
        "cloudAsrProviders": [
            {
                "id": "one",
                "name": "One",
                "protocol": "token-stream-ws",
                "secretKey": "cloud_asr.shared.api_key",
                "endpoint": "wss://one.example.invalid/ws",
                "platforms": ["macos-arm64"],
                "languages": ["en"]
            },
            {
                "id": "two",
                "name": "Two",
                "protocol": "token-stream-ws",
                "secretKey": "cloud_asr.shared.api_key",
                "endpoint": "wss://two.example.invalid/ws",
                "platforms": ["macos-arm64"],
                "languages": ["en"]
            }
        ]
    })
    .to_string();
    assert!(ModelCatalog::from_json(&dup_secret).is_err());
}

#[test]
fn shipped_catalog_general_llms_declare_ask_capability() {
    use dictation_types::{LlmCapability, ModelKind};

    let catalog = ModelCatalog::from_json(include_str!("../../../model-catalog.json")).unwrap();
    let llms: Vec<_> = catalog
        .entries()
        .iter()
        .filter(|model| model.kind == ModelKind::Llm)
        .collect();
    assert!(!llms.is_empty());
    let ask_capable: Vec<_> = llms
        .iter()
        .filter(|model| model.supports_capability(LlmCapability::Ask))
        .collect();
    assert!(!ask_capable.is_empty());
    for model in llms {
        if model.supports_capability(LlmCapability::Correct) {
            assert!(
                model.supports_capability(LlmCapability::Ask),
                "expected general LLM {} to declare ask capability",
                model.id
            );
        } else {
            assert!(
                !model.supports_capability(LlmCapability::Ask),
                "translation-only model {} must not declare ask capability",
                model.id
            );
        }
    }
}

#[test]
fn shipped_catalog_download_urls_pin_commit_revisions() {
    let catalog = ModelCatalog::load(&shipped_catalog_path()).expect("the shipped catalog loads");
    let mut checked_resolve_urls = 0usize;
    for entry in catalog.entries() {
        for file in &entry.files {
            for url in &file.download_urls {
                if let Some((_, after_resolve)) = url.split_once("/resolve/") {
                    checked_resolve_urls += 1;
                    let revision = after_resolve.split('/').next().unwrap_or("");
                    assert!(
                        revision.len() == 40
                            && revision.bytes().all(|byte| byte.is_ascii_hexdigit()),
                        "model {} file '{}' must pin a full commit revision instead of '{revision}': {url}",
                        entry.id,
                        file.path
                    );
                }
            }
        }
    }
    assert!(
        checked_resolve_urls > 0,
        "expected at least one revision-addressed download URL in the shipped catalog"
    );
}
