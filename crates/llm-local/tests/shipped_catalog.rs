use std::collections::BTreeSet;
use std::path::Path;

use dictation_types::{
    ErrorKind, Language, LlmCapability, ModelDescriptor, ModelKind, PlatformTarget,
};
use llm_local::model_facts::{
    BATCH_SIZE, CONTEXT_LENGTH, DISABLE_THINKING, FAMILY, GPU_LAYERS, LLAMA_CPP_ENGINE_ID,
    MAX_NEW_TOKENS, PRESENCE_PENALTY, REPETITION_PENALTY, SEED, TEMPERATURE, TOP_K, TOP_P,
};
use llm_local::{ChatTemplateFamily, LlmLocalConfig, parse_llama_cpp_spec};
use model_store::ModelCatalog;

fn shipped_catalog() -> ModelCatalog {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../model-catalog.json");
    ModelCatalog::load(&path).expect("the shipped catalog is valid")
}

fn with_setting(mut entry: ModelDescriptor, name: &str, value: Option<&str>) -> ModelDescriptor {
    entry.engine_settings.retain(|(n, _)| n != name);
    if let Some(value) = value {
        entry
            .engine_settings
            .push((name.to_owned(), value.to_owned()));
    }
    entry
}

#[test]
fn every_shipped_downloadable_llama_cpp_llm_parses_and_supports_all_desktop_platforms() {
    let catalog = shipped_catalog();
    let required_platforms = [
        PlatformTarget::MacosArm64,
        PlatformTarget::MacosX64,
        PlatformTarget::WindowsX64,
        PlatformTarget::WindowsArm64,
        PlatformTarget::LinuxX64,
        PlatformTarget::LinuxArm64,
    ];

    let local_llms: Vec<&ModelDescriptor> = catalog
        .entries()
        .iter()
        .filter(|entry| {
            entry.kind == ModelKind::Llm && !entry.provided_by_system && !entry.runs_in_cloud
        })
        .collect();
    assert!(
        local_llms.len() >= 4,
        "expected Hy-MT2 Q4/Q8 and Qwen3.5 2B/4B local LLM entries"
    );

    let mut families = BTreeSet::new();
    for entry in local_llms {
        assert_eq!(entry.engine.as_str(), LLAMA_CPP_ENGINE_ID, "{}", entry.id);
        assert!(
            entry.license.as_deref().is_some_and(|l| !l.is_empty()),
            "local LLM entry {} must declare a license",
            entry.id
        );
        assert!(
            !entry.capabilities.is_empty(),
            "local LLM entry {} must declare capabilities",
            entry.id
        );
        for platform in required_platforms {
            assert!(
                entry.supported_platforms.contains(&platform),
                "local LLM entry {} must list desktop platform {platform}",
                entry.id
            );
        }

        let spec = parse_llama_cpp_spec(entry)
            .unwrap_or_else(|err| panic!("local LLM entry {} failed spec check: {err}", entry.id));
        families.insert(spec.family);

        let caps = spec.capabilities();
        assert!(caps.operates_locally);
        assert!(caps.supports_streaming);
        assert_eq!(caps.max_context_tokens, Some(spec.context_length));

        for os in ["macos", "windows", "linux"] {
            let config = LlmLocalConfig::bundled_for_platform(os).unwrap();
            let device = config
                .execution_provider_for(&entry.engine)
                .unwrap_or_else(|err| panic!("missing provider for {} on {os}: {err}", entry.id));
            let args = spec
                .helper_args(
                    Path::new("models/sample"),
                    device,
                    config.threads(),
                    config.penalty_last_n,
                )
                .unwrap_or_else(|err| panic!("helper_args failed for {}: {err}", entry.id));
            assert!(
                args.windows(2)
                    .any(|w| w == ["--family", spec.family.as_str()])
            );
            assert_eq!(
                args.iter().any(|arg| arg == "--disable-thinking"),
                spec.disable_thinking
            );
        }

        match spec.family {
            ChatTemplateFamily::HyMt2 => {
                assert_eq!(entry.capabilities, [LlmCapability::Translate]);
                assert!(!spec.disable_thinking);
                for lang in &entry.supported_languages {
                    assert!(
                        spec.language_name_for(lang).is_some(),
                        "{}: missing languageName entry for supported language {}",
                        entry.id,
                        lang.code()
                    );
                }
                assert_eq!(
                    spec.language_name_for(&Language::parse("ja").unwrap()),
                    Some("Japanese")
                );
                assert_eq!(
                    spec.language_name_for(&Language::parse("zh-Hant-TW").unwrap()),
                    Some("Traditional Chinese")
                );
                assert_eq!(
                    spec.language_name_for(&Language::parse("zh-TW").unwrap()),
                    Some("Traditional Chinese")
                );
                assert_eq!(
                    spec.language_name_for(&Language::parse("zh-HK").unwrap()),
                    Some("Traditional Chinese")
                );
                assert_eq!(
                    spec.language_name_for(&Language::parse("zh-MO").unwrap()),
                    Some("Traditional Chinese")
                );
                assert_eq!(
                    spec.language_name_for(&Language::parse("zh-CN").unwrap()),
                    Some("Chinese")
                );
            }
            ChatTemplateFamily::Qwen35 => {
                assert!(entry.supports_capability(LlmCapability::Correct));
                assert!(entry.supports_capability(LlmCapability::Translate));
                assert!(entry.supports_capability(LlmCapability::Ask));
                assert!(
                    spec.disable_thinking,
                    "{} must explicitly disable thinking mode",
                    entry.id
                );
            }
        }
    }

    assert!(families.contains(&ChatTemplateFamily::HyMt2));
    assert!(families.contains(&ChatTemplateFamily::Qwen35));
}

#[test]
fn missing_or_invalid_local_llm_settings_are_refused() {
    let catalog = shipped_catalog();
    let hy_mt2 = catalog
        .entries()
        .iter()
        .find(|entry| entry.engine_setting(FAMILY) == Some("hy-mt2"))
        .expect("shipped hy-mt2 entry")
        .clone();
    let qwen = catalog
        .entries()
        .iter()
        .find(|entry| entry.engine_setting(FAMILY) == Some("qwen3.5"))
        .expect("shipped qwen3.5 entry")
        .clone();

    for key in [
        FAMILY,
        CONTEXT_LENGTH,
        BATCH_SIZE,
        MAX_NEW_TOKENS,
        GPU_LAYERS,
        TEMPERATURE,
        TOP_P,
        TOP_K,
        REPETITION_PENALTY,
        PRESENCE_PENALTY,
        SEED,
    ] {
        let err = parse_llama_cpp_spec(&with_setting(hy_mt2.clone(), key, None)).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Validation, "missing {key}: {err}");
    }

    let err =
        parse_llama_cpp_spec(&with_setting(qwen.clone(), DISABLE_THINKING, None)).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Validation, "{err}");

    let err = parse_llama_cpp_spec(&with_setting(
        hy_mt2.clone(),
        DISABLE_THINKING,
        Some("true"),
    ))
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Validation, "{err}");

    let err = parse_llama_cpp_spec(&with_setting(
        hy_mt2.clone(),
        FAMILY,
        Some("unknown-family"),
    ))
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Unsupported, "{err}");

    let bad_settings = [
        (CONTEXT_LENGTH, "0"),
        (BATCH_SIZE, "4096"),
        (MAX_NEW_TOKENS, "2048"),
        (TEMPERATURE, "-0.1"),
        (TOP_P, "0.0"),
        (TOP_P, "1.5"),
        (TOP_K, "-1"),
        (REPETITION_PENALTY, "0.9"),
        ("languageName.123", "Invalid"),
        ("languageName.en", "   "),
    ];
    for (key, value) in bad_settings {
        let err =
            parse_llama_cpp_spec(&with_setting(hy_mt2.clone(), key, Some(value))).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Validation, "{key}={value}: {err}");
    }
}

#[test]
fn language_name_resolution_infers_writing_system_from_region_for_any_script() {
    let catalog = shipped_catalog();
    let mut entry = catalog
        .entries()
        .iter()
        .find(|entry| entry.engine_setting(FAMILY) == Some("hy-mt2"))
        .expect("shipped hy-mt2 entry")
        .clone();
    entry.engine_settings.push((
        "languageName.sr-Latn".to_owned(),
        "Serbian Latin".to_owned(),
    ));
    entry
        .engine_settings
        .push(("languageName.sr".to_owned(), "Serbian".to_owned()));

    assert_eq!(
        llm_local::format_target_language_for_model(&entry, &Language::parse("zh-TW").unwrap()),
        Some("Traditional Chinese (zh-TW)".to_owned())
    );
    assert_eq!(
        llm_local::format_target_language_for_model(&entry, &Language::parse("zh-HK").unwrap()),
        Some("Traditional Chinese (zh-HK)".to_owned())
    );
    assert_eq!(
        llm_local::format_target_language_for_model(&entry, &Language::parse("zh-CN").unwrap()),
        Some("Chinese (zh-CN)".to_owned())
    );
    assert_eq!(
        llm_local::format_target_language_for_model(&entry, &Language::parse("sr-ME").unwrap()),
        Some("Serbian Latin (sr-ME)".to_owned())
    );
    assert_eq!(
        llm_local::format_target_language_for_model(&entry, &Language::parse("sr-RS").unwrap()),
        Some("Serbian (sr-RS)".to_owned())
    );
}
