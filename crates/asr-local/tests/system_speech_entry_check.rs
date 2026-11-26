//! Entries start from the shipped catalog entry so required names are not repeated.

use std::path::Path;
use std::sync::Arc;

use asr_local::model_facts::{
    LANGUAGE_MIXING, MAX_AUDIO_SECS, SAMPLE_RATE_HZ, SUPPORTS_HOTWORDS, SUPPORTS_STREAMING,
};
use asr_local::{
    BackendSpec, LocalAsrEngine, ModelBackend, RecognitionTuning, SpeechModel, SystemSpeechSpec,
    built_in_backend_specs, built_in_backends, capabilities_of,
};
use dictation_api::AsrEngine;
use dictation_api::fakes::{FakeClock, FakeModelStore};
use dictation_types::{
    AppError, AppResult, AsrOptions, CancelToken, ErrorKind, Language, LanguageMixing, Languages,
    ModelDescriptor, ModelFile, ModelId, ModelKind, PlatformTarget, ProviderId,
    ProviderRestriction,
};
use model_store::ModelCatalog;

fn spec() -> SystemSpeechSpec {
    SystemSpeechSpec::new()
}

fn shipped_entry() -> ModelDescriptor {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../model-catalog.json");
    let catalog = ModelCatalog::load(&path).expect("the shipped catalog is valid");
    catalog
        .entries()
        .iter()
        .find(|entry| entry.engine == spec().engine_id())
        .expect("the shipped catalog has a model for system-speech")
        .clone()
}

fn complete_entry() -> ModelDescriptor {
    let mut entry = shipped_entry();
    entry.id = ModelId::new("system-model-a");
    entry.name = "Test system model".to_owned();
    entry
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

fn minimal_entry(languages: &[&str], settings: &[(&str, &str)]) -> ModelDescriptor {
    ModelDescriptor {
        id: ModelId::new("sys-minimal"),
        name: "Minimal system speech".to_owned(),
        kind: ModelKind::Asr,
        engine: spec().engine_id(),
        group: None,
        license: None,
        capabilities: Vec::new(),
        recommended_for: Vec::new(),
        files: Vec::new(),
        provided_by_system: true,
        runs_in_cloud: false,
        named_paths: Vec::new(),
        engine_settings: settings
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect(),
        supported_platforms: vec![PlatformTarget::MacosArm64, PlatformTarget::MacosX64],
        supported_languages: languages
            .iter()
            .map(|code| Language::parse(code).expect("valid language tag"))
            .collect(),
    }
}

fn assert_refused(what: &str, entry: &ModelDescriptor) {
    let err = spec()
        .check(entry)
        .err()
        .unwrap_or_else(|| panic!("an entry with {what} was accepted"));
    assert_eq!(err.kind, ErrorKind::Validation, "{what}: {err}");
}

struct CheckOnlyBackend;

impl BackendSpec for CheckOnlyBackend {
    fn engine_id(&self) -> ProviderId {
        spec().engine_id()
    }

    fn check(&self, model: &ModelDescriptor) -> AppResult<()> {
        spec().check(model)
    }
}

impl ModelBackend for CheckOnlyBackend {
    fn load(
        &self,
        _model: &ModelDescriptor,
        _dir: &Path,
        _tuning: &RecognitionTuning,
        _cancel: &CancelToken,
    ) -> AppResult<Box<dyn SpeechModel>> {
        Err(AppError::unsupported("not loaded in spec tests"))
    }
}

#[test]
fn built_in_specs_include_system_speech_while_in_process_backends_do_not() {
    let id = spec().engine_id();
    assert_eq!(id.as_str(), "system-speech");

    let specs = built_in_backend_specs();
    let found = specs
        .iter()
        .find(|engine| engine.engine_id() == id)
        .expect("the description list always includes system-speech");
    found.check(&complete_entry()).expect("accepted");

    let has_in_process_backend = built_in_backends()
        .iter()
        .any(|backend| backend.engine_id() == id);
    assert!(
        !has_in_process_backend,
        "system-speech runs out-of-process and must not be registered in built_in_backends"
    );
}

#[test]
fn the_shipped_catalog_entry_declares_expected_system_speech_capabilities() {
    let entry = shipped_entry();
    assert_eq!(entry.kind, ModelKind::Asr);
    assert!(entry.provided_by_system);
    assert!(entry.files.is_empty());
    assert!(
        entry.supported_platforms.iter().all(|platform| matches!(
            platform,
            PlatformTarget::MacosArm64 | PlatformTarget::MacosX64
        )),
        "unexpected platforms: {:?}",
        entry.supported_platforms
    );

    spec().check(&entry).expect("valid spec");
    let caps = capabilities_of(&entry).expect("valid capabilities");
    assert_eq!(caps.language_mixing, LanguageMixing::FirstOnly);
    assert!(!caps.supports_hotwords);
    assert!(caps.supports_streaming);
    assert!(caps.operates_locally);
}

#[test]
fn the_check_does_not_depend_on_the_models_id_or_name() {
    for id in ["system-a", "system-b", "another.system_2"] {
        let mut entry = complete_entry();
        entry.id = ModelId::new(id);
        entry.name = format!("Test model {id}");
        spec().check(&entry).expect("accepted");
    }
}

#[test]
fn entries_of_wrong_kind_or_engine_are_refused() {
    for kind in [ModelKind::Llm, ModelKind::Vad, ModelKind::Diarization] {
        let mut entry = complete_entry();
        entry.kind = kind;
        assert_refused(&format!("kind {kind:?}"), &entry);
    }

    let mut wrong_engine = complete_entry();
    wrong_engine.engine = ProviderId::new("other-engine");
    assert_refused("another engine", &wrong_engine);
}

#[test]
fn non_system_entries_and_entries_with_download_files_are_refused() {
    let mut downloadable = complete_entry();
    downloadable.provided_by_system = false;
    assert_refused("providedBySystem = false", &downloadable);

    let mut with_files = complete_entry();
    with_files.files.push(ModelFile {
        path: "weights.bin".to_owned(),
        size_bytes: 128,
        sha256: "ab".repeat(32),
        download_urls: vec!["https://example.invalid/weights.bin".to_owned()],
        unpack: None,
    });
    assert_refused("download files on a system model", &with_files);
}

#[test]
fn missing_or_invalid_numeric_and_capability_settings_are_refused() {
    let complete = complete_entry();

    let missing_rate = with_setting(complete.clone(), SAMPLE_RATE_HZ, None);
    let err = spec()
        .check(&missing_rate)
        .expect_err("missing sampleRateHz");
    assert_eq!(err.kind, ErrorKind::Validation, "{err}");
    assert!(err.message.contains(SAMPLE_RATE_HZ), "{err}");

    for bad_rate in ["", "0", "-16000", "16000.5", "fast", "4294967296"] {
        assert_refused(
            &format!("{SAMPLE_RATE_HZ} = '{bad_rate}'"),
            &with_setting(complete.clone(), SAMPLE_RATE_HZ, Some(bad_rate)),
        );
    }

    for bad_max in ["", "0", "-1", "30s", "12.5"] {
        assert_refused(
            &format!("{MAX_AUDIO_SECS} = '{bad_max}'"),
            &with_setting(complete.clone(), MAX_AUDIO_SECS, Some(bad_max)),
        );
    }
    spec()
        .check(&with_setting(complete.clone(), MAX_AUDIO_SECS, Some("60")))
        .expect("positive maxAudioSecs is valid");
    spec()
        .check(&with_setting(complete.clone(), MAX_AUDIO_SECS, None))
        .expect("omitted maxAudioSecs is valid");

    let missing_mixing = with_setting(complete.clone(), LANGUAGE_MIXING, None);
    let err = spec()
        .check(&missing_mixing)
        .expect_err("missing languageMixing");
    assert_eq!(err.kind, ErrorKind::Validation, "{err}");
    assert!(err.message.contains(LANGUAGE_MIXING), "{err}");

    for bad_mixing in ["", "mixed", "ONE", "FIRST-ONLY", "auto-detect-one", "two"] {
        assert_refused(
            &format!("{LANGUAGE_MIXING} = '{bad_mixing}'"),
            &with_setting(complete.clone(), LANGUAGE_MIXING, Some(bad_mixing)),
        );
    }
    spec()
        .check(&with_setting(
            complete.clone(),
            LANGUAGE_MIXING,
            Some("one"),
        ))
        .expect("single-language system speech catalog entry is valid");
    spec()
        .check(&with_setting(
            complete.clone(),
            LANGUAGE_MIXING,
            Some("first-only"),
        ))
        .expect("first-only system speech catalog entry is valid");

    for bad_hotwords in ["true", "yes", "1", ""] {
        assert_refused(
            &format!("{SUPPORTS_HOTWORDS} = '{bad_hotwords}'"),
            &with_setting(complete.clone(), SUPPORTS_HOTWORDS, Some(bad_hotwords)),
        );
    }
    spec()
        .check(&with_setting(complete.clone(), SUPPORTS_HOTWORDS, None))
        .expect("omitted supportsHotwords means false");
    spec()
        .check(&with_setting(
            complete.clone(),
            SUPPORTS_HOTWORDS,
            Some("false"),
        ))
        .expect("supportsHotwords = false is valid");
    for bad_streaming in ["yes", "1", "", "TRUE"] {
        assert_refused(
            &format!("{SUPPORTS_STREAMING} = '{bad_streaming}'"),
            &with_setting(complete.clone(), SUPPORTS_STREAMING, Some(bad_streaming)),
        );
    }
    spec()
        .check(&with_setting(complete.clone(), SUPPORTS_STREAMING, None))
        .expect("omitted supportsStreaming means false");
    spec()
        .check(&with_setting(
            complete.clone(),
            SUPPORTS_STREAMING,
            Some("false"),
        ))
        .expect("supportsStreaming = false is valid");
    spec()
        .check(&with_setting(complete, SUPPORTS_STREAMING, Some("true")))
        .expect("supportsStreaming = true is valid");
}

#[test]
fn missing_or_malformed_locale_mappings_are_refused() {
    let no_locales = minimal_entry(
        &["is-IS"],
        &[(SAMPLE_RATE_HZ, "16000"), (LANGUAGE_MIXING, "one")],
    );
    assert_refused("no locale.* settings", &no_locales);

    for bad_key in ["locale.", "locale.123", "locale.is--IS", "locale.a"] {
        let entry = minimal_entry(
            &["is-IS"],
            &[
                (SAMPLE_RATE_HZ, "16000"),
                (LANGUAGE_MIXING, "one"),
                ("locale.is-IS", "is_IS"),
                (bad_key, "is_IS"),
            ],
        );
        assert_refused(&format!("invalid key '{bad_key}'"), &entry);
    }

    for bad_value in ["", "   ", "123", "is IS", "is__IS"] {
        let entry = minimal_entry(
            &["is-IS"],
            &[
                (SAMPLE_RATE_HZ, "16000"),
                (LANGUAGE_MIXING, "one"),
                ("locale.is-IS", bad_value),
            ],
        );
        assert_refused(&format!("invalid locale value '{bad_value}'"), &entry);
    }

    let duplicate_normalized = minimal_entry(
        &["is-IS"],
        &[
            (SAMPLE_RATE_HZ, "16000"),
            (LANGUAGE_MIXING, "one"),
            ("locale.is-IS", "is_IS"),
            ("locale.is_is", "is_IS"),
        ],
    );
    assert_refused("duplicate normalized locale key", &duplicate_normalized);

    let no_languages = minimal_entry(
        &[],
        &[
            (SAMPLE_RATE_HZ, "16000"),
            (LANGUAGE_MIXING, "one"),
            ("locale.is-IS", "is_IS"),
        ],
    );
    assert_refused("empty supported_languages", &no_languages);
}

#[test]
fn every_supported_language_must_resolve_to_a_locale_mapping() {
    let bare_unmapped = minimal_entry(
        &["is"],
        &[
            (SAMPLE_RATE_HZ, "16000"),
            (LANGUAGE_MIXING, "one"),
            ("locale.is-IS", "is_IS"),
        ],
    );
    assert_refused("bare language without bare locale mapping", &bare_unmapped);

    let sibling_region_unmapped = minimal_entry(
        &["ta-IN", "ta-SG"],
        &[
            (SAMPLE_RATE_HZ, "16000"),
            (LANGUAGE_MIXING, "one"),
            ("locale.ta-IN", "ta_IN"),
        ],
    );
    assert_refused("unmapped regional variant", &sibling_region_unmapped);

    let fallback_valid = minimal_entry(
        &["sw-Latn-KE", "ta-SG", "zh-yue-HK"],
        &[
            (SAMPLE_RATE_HZ, "16000"),
            (LANGUAGE_MIXING, "one"),
            ("locale.sw-Latn", "sw_KE"),
            ("locale.ta", "ta_IN"),
            ("locale.yue-HK", "zh_HK"),
        ],
    );
    spec()
        .check(&fallback_valid)
        .expect("narrower tags matching broader locale keys are accepted");
}

#[test]
fn requesting_multiple_languages_on_shipped_system_speech_is_accepted() {
    let entry = shipped_entry();
    let caps = capabilities_of(&entry).expect("valid capabilities");
    let engine = LocalAsrEngine::new(
        Arc::new(CheckOnlyBackend),
        Arc::new(FakeModelStore::new(vec![entry.clone()])),
        Arc::new(FakeClock::new(0)),
        entry.clone(),
        RecognitionTuning::bundled().expect("bundled config loads"),
    )
    .expect("engine constructs from shipped entry");

    for spec_list in [
        "zh-CN+en-US",
        "de-DE+ja-JP",
        "zh-CN+zh-TW",
        "en-US+en-GB",
        "zh-CN+en-US+ja-JP+ko-KR+fr-FR+de-DE",
    ] {
        let langs = Languages::parse(spec_list).expect("valid languages");
        let opts = AsrOptions::new(langs.clone());
        assert_eq!(caps.check_options(&opts, None), Vec::new(), "{spec_list}");
        asr_local::check_locale_variants(&entry, &langs)
            .unwrap_or_else(|err| panic!("{spec_list} must be accepted: {err}"));
        engine
            .start(opts)
            .unwrap_or_else(|err| panic!("engine.start failed for {spec_list}: {err}"));
    }

    let unsupported = AsrOptions::new(Languages::parse("zh-CN+sw").unwrap());
    assert_eq!(
        caps.check_options(&unsupported, None),
        vec![ProviderRestriction::UnsupportedLanguages(vec![
            Language::parse("sw").unwrap()
        ])]
    );
}

#[test]
fn locale_mapping_helpers_check_first_language_for_first_only_and_guard_single_locale_entries() {
    let entry = shipped_entry();
    let mappings = asr_local::locale_mappings(&entry);
    assert_eq!(mappings.get("zh-CN").map(String::as_str), Some("zh_CN"));
    assert_eq!(mappings.get("zh-TW").map(String::as_str), Some("zh_TW"));
    assert_eq!(mappings.get("de-DE").map(String::as_str), Some("de_DE"));

    assert_eq!(
        asr_local::resolve_locale_for_language(&entry, &Language::parse("zh-Hans-CN").unwrap()),
        Some("zh_CN".to_owned())
    );
    assert_eq!(
        asr_local::resolve_locale_for_language(&entry, &Language::parse("zh-Hant-TW").unwrap()),
        Some("zh_TW".to_owned())
    );
    assert_eq!(
        asr_local::resolve_locale_for_language(&entry, &Language::parse("sw").unwrap()),
        None
    );

    for combo in [
        "zh-CN+zh-Hans",
        "zh-CN+zh-TW",
        "zh-Hans+zh-Hant",
        "zh-CN+en-US",
        "zh-CN+sw",
        "de-DE+de-AT",
        "pt-BR+pt-PT",
    ] {
        let langs = Languages::parse(combo).unwrap();
        asr_local::check_locale_variants(&entry, &langs)
            .unwrap_or_else(|err| panic!("shipped first-only entry must accept {combo}: {err}"));
    }

    for unmapped_spec in ["sw", "sw+zh-CN"] {
        let unmapped = Languages::parse(unmapped_spec).unwrap();
        let err = asr_local::check_locale_variants(&entry, &unmapped).unwrap_err();
        assert_eq!(
            err.kind,
            ErrorKind::UnsupportedLanguage,
            "{unmapped_spec}: {err}"
        );
    }

    let single_locale_entry = with_setting(entry.clone(), LANGUAGE_MIXING, Some("one"));
    let same_locale = Languages::parse("zh-CN+zh-Hans").unwrap();
    asr_local::check_locale_variants(&single_locale_entry, &same_locale)
        .expect("tags resolving to one system locale must be accepted");

    for pair in [
        "zh-CN+zh-TW",
        "zh-Hans+zh-Hant",
        "de-DE+de-AT",
        "pt-BR+pt-PT",
    ] {
        let langs = Languages::parse(pair).unwrap();
        let err = asr_local::check_locale_variants(&single_locale_entry, &langs)
            .expect_err(&format!("{pair} maps to multiple locales and must fail"));
        assert_eq!(
            err.kind,
            ErrorKind::UnsupportedLanguageVariants,
            "{pair}: {err}"
        );
    }

    let non_locale_model = ModelDescriptor {
        engine_settings: vec![
            (SAMPLE_RATE_HZ.to_owned(), "16000".to_owned()),
            (LANGUAGE_MIXING.to_owned(), "one".to_owned()),
        ],
        ..entry
    };
    let pair = Languages::parse("zh-CN+zh-TW").unwrap();
    asr_local::check_locale_variants(&non_locale_model, &pair)
        .expect("models without locale.* settings do not enforce locale-variant checks");
}
