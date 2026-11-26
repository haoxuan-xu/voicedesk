//! Unit and behavioral tests for macOS minimum version gating before spawning bundled system
//! helpers (`system-llm`, `system-translate`).

use std::path::Path;

use dictation_api::LlmEngine;
use dictation_types::{
    ErrorKind, Language, LlmCaps, LlmMessage, LlmRequest, ProviderId, TranslationRequest,
};
use llm_local::{
    Availability, LlmLocalConfig, OsVersion, SubprocessCommand, SubprocessLlmEngine,
    SubprocessTranslationEngine, TranslationAvailability, TranslationUnavailableReason,
    UnavailableReason, current_macos_version, macos_version_below_minimum,
    minimum_system_helper_macos_version, parse_minimum_macos_version_json,
};

#[test]
fn os_version_parses_orders_and_rejects_malformed_strings() {
    assert_eq!(OsVersion::parse("26").unwrap(), OsVersion::new(26, 0, 0));
    assert_eq!(OsVersion::parse("26.0").unwrap(), OsVersion::new(26, 0, 0));
    assert_eq!(
        OsVersion::parse("  26.7.2 \n").unwrap(),
        OsVersion::new(26, 7, 2)
    );
    assert_eq!(OsVersion::new(26, 0, 0).to_string(), "26.0");
    assert_eq!(OsVersion::new(26, 7, 2).to_string(), "26.7.2");

    assert!(OsVersion::new(13, 3, 0) < OsVersion::new(15, 5, 0));
    assert!(OsVersion::new(15, 5, 0) < OsVersion::new(25, 9, 9));
    assert!(OsVersion::new(25, 9, 9) < OsVersion::new(26, 0, 0));
    assert!(OsVersion::new(26, 0, 0) < OsVersion::new(26, 0, 1));
    assert!(OsVersion::new(26, 0, 1) < OsVersion::new(26, 7, 2));

    for bad in ["", "   ", "26.", ".0", "26..0", "26.0.0.1", "26.a", "-1.0"] {
        assert_eq!(
            OsVersion::parse(bad).unwrap_err().kind,
            ErrorKind::Validation,
            "expected validation error for '{bad}'"
        );
    }
}

#[test]
fn minimum_macos_version_matches_single_source_helpers_config() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../helpers/system-helpers.json");
    let raw = std::fs::read_to_string(&path).expect("helpers/system-helpers.json must exist");
    let parsed = parse_minimum_macos_version_json(&raw).expect("valid system-helpers.json");
    assert_eq!(minimum_system_helper_macos_version(), parsed);

    assert_eq!(
        parse_minimum_macos_version_json(r#"{"minimumMacosVersion":"26.0","extra":1}"#)
            .unwrap_err()
            .kind,
        ErrorKind::Validation
    );
    assert_eq!(
        parse_minimum_macos_version_json(r#"{"minimumMacosVersion":"not-a-version"}"#)
            .unwrap_err()
            .kind,
        ErrorKind::Validation
    );
}

#[test]
fn macos_version_below_minimum_handles_boundaries_and_non_macos() {
    let min = minimum_system_helper_macos_version();
    assert_eq!(macos_version_below_minimum(None, min), None);
    assert_eq!(
        macos_version_below_minimum(Some(OsVersion::new(13, 3, 0)), min),
        Some(OsVersion::new(13, 3, 0))
    );
    assert_eq!(
        macos_version_below_minimum(Some(OsVersion::new(15, 5, 0)), min),
        Some(OsVersion::new(15, 5, 0))
    );
    assert_eq!(
        macos_version_below_minimum(Some(OsVersion::new(25, 9, 9)), min),
        Some(OsVersion::new(25, 9, 9))
    );
    assert_eq!(macos_version_below_minimum(Some(min), min), None);
    assert_eq!(
        macos_version_below_minimum(
            Some(OsVersion::new(min.major, min.minor, min.patch + 1)),
            min
        ),
        None
    );
    assert_eq!(
        macos_version_below_minimum(Some(OsVersion::new(min.major + 1, 0, 0)), min),
        None
    );

    if cfg!(target_os = "macos") {
        let host = current_macos_version().expect("macOS must report kern.osproductversion");
        assert!(host.major > 0, "unexpected host macOS version: {host}");
    } else {
        assert_eq!(current_macos_version(), None);
    }
}

#[test]
fn system_translate_engine_blocks_old_macos_before_spawning_helper() {
    let config = LlmLocalConfig::bundled().unwrap();
    let nonexistent = SubprocessCommand::new("/nonexistent/voicedeck-system-translate-helper");

    for old in [
        OsVersion::new(13, 3, 0),
        OsVersion::new(15, 5, 0),
        OsVersion::new(25, 9, 9),
    ] {
        let engine = SubprocessTranslationEngine::new(
            ProviderId::new("system-translate"),
            nonexistent.clone(),
            config.clone(),
        )
        .unwrap()
        .with_host_macos_version(Some(old));

        assert!(matches!(
            engine.check_availability().unwrap(),
            TranslationAvailability::Unavailable {
                reason: TranslationUnavailableReason::UnsupportedOsVersion,
                ..
            }
        ));

        let pair_err = engine
            .check_language_pairs(
                &[Language::parse("zh").unwrap()],
                &Language::parse("en").unwrap(),
            )
            .unwrap_err();
        assert_eq!(
            pair_err.kind,
            ErrorKind::SystemTranslationUnsupportedOsVersion,
            "old={old}: {pair_err}"
        );

        let translate_req = TranslationRequest {
            text: "你好".to_owned(),
            source_language: Some(Language::parse("zh").unwrap()),
            source_language_candidates: Vec::new(),
            target_language: Language::parse("en").unwrap(),
        };
        let translate_err = engine.translate(&translate_req).unwrap_err();
        assert_eq!(
            translate_err.kind,
            ErrorKind::SystemTranslationUnsupportedOsVersion,
            "old={old}: {translate_err}"
        );

        let complete_err = engine
            .complete_text(
                LlmRequest::new(vec![LlmMessage::user("ignored")]).with_translation(translate_req),
            )
            .unwrap_err();
        assert_eq!(
            complete_err.kind,
            ErrorKind::SystemTranslationUnsupportedOsVersion,
            "old={old}: {complete_err}"
        );
    }

    let min = minimum_system_helper_macos_version();
    for allowed in [Some(min), None] {
        let engine = SubprocessTranslationEngine::new(
            ProviderId::new("system-translate"),
            nonexistent.clone(),
            config.clone(),
        )
        .unwrap()
        .with_host_macos_version(allowed);
        assert_eq!(
            engine.check_availability().unwrap_err().kind,
            ErrorKind::NotFound,
            "allowed={allowed:?} should reach spawn"
        );
    }
}

#[test]
fn system_llm_engine_blocks_old_macos_before_spawning_helper() {
    let config = LlmLocalConfig::bundled().unwrap();
    let min = minimum_system_helper_macos_version();
    let nonexistent = SubprocessCommand::new("/nonexistent/voicedeck-system-llm-helper");

    for old in [
        OsVersion::new(13, 3, 0),
        OsVersion::new(15, 5, 0),
        OsVersion::new(25, 9, 9),
    ] {
        let engine = SubprocessLlmEngine::new(
            ProviderId::new("system-llm"),
            LlmCaps::new(true, true),
            nonexistent.clone(),
            config.clone(),
        )
        .unwrap()
        .with_minimum_macos_version(min)
        .with_host_macos_version(Some(old));

        assert!(matches!(
            engine.check_availability().unwrap(),
            Availability::Unavailable {
                reason: UnavailableReason::UnsupportedOsVersion,
                ..
            }
        ));

        let complete_err = engine
            .complete_text(LlmRequest::new(vec![LlmMessage::user("hello")]))
            .unwrap_err();
        assert_eq!(
            complete_err.kind,
            ErrorKind::Unsupported,
            "old={old}: {complete_err}"
        );
    }

    let allowed_engine = SubprocessLlmEngine::new(
        ProviderId::new("system-llm"),
        LlmCaps::new(true, true),
        nonexistent.clone(),
        config.clone(),
    )
    .unwrap()
    .with_minimum_macos_version(min)
    .with_host_macos_version(Some(min));
    assert_eq!(
        allowed_engine.check_availability().unwrap_err().kind,
        ErrorKind::NotFound
    );

    let ungated_local = SubprocessLlmEngine::new(
        ProviderId::new("llama-cpp"),
        LlmCaps::new(true, true),
        nonexistent,
        config,
    )
    .unwrap()
    .with_host_macos_version(Some(OsVersion::new(13, 3, 0)));
    assert_eq!(
        ungated_local.check_availability().unwrap_err().kind,
        ErrorKind::NotFound
    );
}
