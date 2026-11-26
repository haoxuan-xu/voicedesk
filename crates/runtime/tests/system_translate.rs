//! Integration tests for macOS system translation routing, catalog capabilities, platform
//! filtering, and read-only language-pair checks in `runtime`.
//!
//! Launches this test binary itself with `--helper <mode>` as a fake `system-translate` helper.

use std::collections::BTreeMap;
use std::env;
use std::io::{self, BufReader};
use std::panic::catch_unwind;
use std::path::Path;
use std::process::{ExitCode, exit};
use std::thread;
use std::time::Duration;

use dictation_types::{
    AppError, ErrorKind, Language, LlmCapability, ModelId, ModelKind, PlatformTarget, ProviderId,
};
use llm_local::translate_wire::{
    AvailabilityReply, HelloReply, LanguagePairStatus, LanguagePairStatusItem, LanguagePairsReply,
    PROTOCOL_VERSION, Reply, Request, TranslatedReply, TranslationUnavailableReason, WireError,
    read_raw_line, write_reply,
};
use llm_local::{
    LlmLocalConfig, OsVersion, SubprocessCommand, minimum_system_helper_macos_version,
};
use model_store::ModelCatalog;
use runtime::{
    LlmAvailability, LlmUnavailableKind, SYSTEM_LLM_ENGINE, SYSTEM_TRANSLATE_ENGINE,
    check_llm_model_for_macos_version, check_system_translation_pairs_for_macos_version,
    list_llm_availability_for_macos_version,
};

fn run_helper(args: &[String]) -> ExitCode {
    let mode = args.first().map(String::as_str).unwrap_or("available");
    let stdin = io::stdin();
    let mut reader = BufReader::new(stdin.lock());
    let stdout = io::stdout();
    let mut out = stdout.lock();

    while let Ok(Some(raw)) = read_raw_line(&mut reader) {
        let Ok(request) = serde_json::from_slice::<Request>(&raw) else {
            return ExitCode::from(1);
        };
        let reply = match request {
            Request::Hello(_) => Reply::Hello(HelloReply {
                protocol_version: PROTOCOL_VERSION,
            }),
            Request::CheckAvailability(_) => match mode {
                "available" => Reply::Availability(AvailabilityReply::available(vec![
                    "en".to_owned(),
                    "ja".to_owned(),
                    "zh".to_owned(),
                ])),
                "unavailable-os" => Reply::Availability(AvailabilityReply::unavailable(
                    TranslationUnavailableReason::UnsupportedOsVersion,
                    Some("requires macOS 26".to_owned()),
                )),
                _ => Reply::Availability(AvailabilityReply::unavailable(
                    TranslationUnavailableReason::Other,
                    Some("unavailable".to_owned()),
                )),
            },
            Request::CheckLanguagePairs(req) => {
                if mode == "unavailable-os" {
                    Reply::Error(WireError::from(
                        &AppError::system_translation_unsupported_os_version("requires macOS 26"),
                    ))
                } else {
                    let items = req
                        .source_languages
                        .iter()
                        .map(|src| {
                            let status = if req.target_language == "fi" || src == "fi" {
                                LanguagePairStatus::Unsupported
                            } else if src == &req.target_language {
                                LanguagePairStatus::SameLanguage
                            } else if src == "ja" {
                                LanguagePairStatus::Installed
                            } else {
                                LanguagePairStatus::NotInstalled
                            };
                            LanguagePairStatusItem {
                                source_language: src.clone(),
                                target_language: req.target_language.clone(),
                                status,
                            }
                        })
                        .collect();
                    Reply::LanguagePairs(LanguagePairsReply { items })
                }
            }
            Request::Translate(req) => Reply::Translated(TranslatedReply {
                text: format!("translated:{}", req.text),
                source_language: req.source_language.unwrap_or_else(|| "zh".to_owned()),
                target_language: req.target_language,
            }),
        };
        if write_reply(&mut out, &reply).is_err() {
            return ExitCode::from(1);
        }
    }
    ExitCode::SUCCESS
}

fn helper_command(mode: &str) -> SubprocessCommand {
    SubprocessCommand::new(env::current_exe().expect("current test binary path"))
        .with_args(["--helper", mode])
}

fn shipped_catalog() -> ModelCatalog {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../model-catalog.json");
    ModelCatalog::load(&path).expect("shipped model-catalog.json loads")
}

fn shipped_catalog_lists_system_translate_only_on_macos_with_translate_capability() {
    let catalog = shipped_catalog();
    let entry = catalog
        .get(&ModelId::new("system-translate"))
        .expect("shipped catalog must contain system-translate");
    assert_eq!(entry.kind, ModelKind::Llm);
    assert_eq!(entry.engine.as_str(), SYSTEM_TRANSLATE_ENGINE);
    assert!(entry.provided_by_system);
    assert!(!entry.runs_in_cloud);
    assert!(entry.files.is_empty());
    assert!(entry.engine_settings.is_empty());
    assert_eq!(
        entry.supported_platforms,
        vec![PlatformTarget::MacosArm64, PlatformTarget::MacosX64]
    );
    assert_eq!(entry.capabilities, vec![LlmCapability::Translate]);
    assert!(entry.supports_capability(LlmCapability::Translate));
    assert!(!entry.supports_capability(LlmCapability::Correct));
    assert!(entry.recommended_for.is_empty());

    let config = LlmLocalConfig::bundled().unwrap();
    let min = minimum_system_helper_macos_version();
    let helpers = BTreeMap::from([(
        ProviderId::new(SYSTEM_TRANSLATE_ENGINE),
        helper_command("available"),
    )]);
    for non_mac in [
        PlatformTarget::WindowsX64,
        PlatformTarget::WindowsArm64,
        PlatformTarget::LinuxX64,
        PlatformTarget::LinuxArm64,
    ] {
        let listed = list_llm_availability_for_macos_version(
            &catalog,
            Some(non_mac),
            &helpers,
            &config,
            None,
            None,
            None,
        );
        assert!(
            !listed
                .iter()
                .any(|item| item.descriptor.id.as_str() == "system-translate"),
            "system-translate must not appear on {non_mac:?}"
        );
    }

    for mac in [PlatformTarget::MacosArm64, PlatformTarget::MacosX64] {
        let listed = list_llm_availability_for_macos_version(
            &catalog,
            Some(mac),
            &helpers,
            &config,
            None,
            None,
            Some(min),
        );
        let item = listed
            .iter()
            .find(|item| item.descriptor.id.as_str() == "system-translate")
            .expect("system-translate must appear on macOS");
        assert_eq!(item.availability, LlmAvailability::Available);
        assert_eq!(item.descriptor.capabilities, vec![LlmCapability::Translate]);
    }
}

fn check_llm_model_and_language_pairs_route_through_system_translate_protocol() {
    let config = LlmLocalConfig::bundled().unwrap();
    let min = minimum_system_helper_macos_version();
    let catalog = shipped_catalog();
    let entry = catalog.get(&ModelId::new("system-translate")).unwrap();

    assert!(matches!(
        check_llm_model_for_macos_version(entry, &BTreeMap::new(), &config, None, None, Some(min)),
        LlmAvailability::Unavailable {
            kind: LlmUnavailableKind::HelperMissing,
            ..
        }
    ));
    let missing_pairs = check_system_translation_pairs_for_macos_version(
        &BTreeMap::new(),
        &config,
        &[Language::parse("zh").unwrap()],
        &Language::parse("en").unwrap(),
        Some(min),
    )
    .unwrap_err();
    assert_eq!(missing_pairs.kind, ErrorKind::Unsupported);

    let old_os_helpers = BTreeMap::from([(
        ProviderId::new(SYSTEM_TRANSLATE_ENGINE),
        helper_command("unavailable-os"),
    )]);
    assert!(matches!(
        check_llm_model_for_macos_version(entry, &old_os_helpers, &config, None, None, Some(min)),
        LlmAvailability::Unavailable {
            kind: LlmUnavailableKind::SystemTranslationUnsupportedOsVersion,
            ..
        }
    ));
    let old_os_pairs = check_system_translation_pairs_for_macos_version(
        &old_os_helpers,
        &config,
        &[Language::parse("zh").unwrap()],
        &Language::parse("en").unwrap(),
        Some(min),
    )
    .unwrap_err();
    assert_eq!(
        old_os_pairs.kind,
        ErrorKind::SystemTranslationUnsupportedOsVersion
    );

    let ready_helpers = BTreeMap::from([(
        ProviderId::new(SYSTEM_TRANSLATE_ENGINE),
        helper_command("available"),
    )]);
    assert_eq!(
        check_llm_model_for_macos_version(entry, &ready_helpers, &config, None, None, Some(min)),
        LlmAvailability::Available
    );
    let pairs = check_system_translation_pairs_for_macos_version(
        &ready_helpers,
        &config,
        &[
            Language::parse("zh").unwrap(),
            Language::parse("ja").unwrap(),
            Language::parse("en").unwrap(),
            Language::parse("fi").unwrap(),
        ],
        &Language::parse("en").unwrap(),
        Some(min),
    )
    .unwrap();
    assert_eq!(
        pairs
            .iter()
            .map(|item| (item.source_language.as_str(), item.status))
            .collect::<Vec<_>>(),
        vec![
            ("zh", LanguagePairStatus::NotInstalled),
            ("ja", LanguagePairStatus::Installed),
            ("en", LanguagePairStatus::SameLanguage),
            ("fi", LanguagePairStatus::Unsupported),
        ]
    );
}

fn old_macos_is_rejected_before_spawning_system_translate_and_system_llm_helpers() {
    let config = LlmLocalConfig::bundled().unwrap();
    let catalog = shipped_catalog();
    let translate_entry = catalog.get(&ModelId::new("system-translate")).unwrap();
    let llm_entry = catalog.get(&ModelId::new("system-llm")).unwrap();
    let min = minimum_system_helper_macos_version();

    let unspawnable_helpers = BTreeMap::from([
        (
            ProviderId::new(SYSTEM_TRANSLATE_ENGINE),
            SubprocessCommand::new("/nonexistent/voicedeck-system-translate"),
        ),
        (
            ProviderId::new(SYSTEM_LLM_ENGINE),
            SubprocessCommand::new("/nonexistent/voicedeck-system-llm"),
        ),
    ]);

    for old in [
        OsVersion::new(13, 3, 0),
        OsVersion::new(15, 5, 0),
        OsVersion::new(25, 9, 9),
    ] {
        assert!(
            matches!(
                check_llm_model_for_macos_version(
                    translate_entry,
                    &unspawnable_helpers,
                    &config,
                    None,
                    None,
                    Some(old),
                ),
                LlmAvailability::Unavailable {
                    kind: LlmUnavailableKind::SystemTranslationUnsupportedOsVersion,
                    ..
                }
            ),
            "system-translate must report SystemTranslationUnsupportedOsVersion on macOS {old}"
        );

        let pair_err = check_system_translation_pairs_for_macos_version(
            &unspawnable_helpers,
            &config,
            &[Language::parse("zh").unwrap()],
            &Language::parse("en").unwrap(),
            Some(old),
        )
        .unwrap_err();
        assert_eq!(
            pair_err.kind,
            ErrorKind::SystemTranslationUnsupportedOsVersion,
            "pair check on macOS {old}: {pair_err}"
        );

        assert!(
            matches!(
                check_llm_model_for_macos_version(
                    llm_entry,
                    &unspawnable_helpers,
                    &config,
                    None,
                    None,
                    Some(old),
                ),
                LlmAvailability::Unavailable {
                    kind: LlmUnavailableKind::UnsupportedOsVersion,
                    ..
                }
            ),
            "system-llm must report UnsupportedOsVersion on macOS {old}"
        );
    }

    let ready_helpers = BTreeMap::from([(
        ProviderId::new(SYSTEM_TRANSLATE_ENGINE),
        helper_command("available"),
    )]);
    assert_eq!(
        check_llm_model_for_macos_version(
            translate_entry,
            &ready_helpers,
            &config,
            None,
            None,
            Some(min),
        ),
        LlmAvailability::Available
    );
    let pairs = check_system_translation_pairs_for_macos_version(
        &ready_helpers,
        &config,
        &[Language::parse("ja").unwrap()],
        &Language::parse("en").unwrap(),
        Some(min),
    )
    .unwrap();
    assert_eq!(pairs.len(), 1);
    assert_eq!(pairs[0].status, LanguagePairStatus::Installed);
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().collect();
    if args.get(1).map(String::as_str) == Some("--helper") {
        return run_helper(&args[2..]);
    }

    thread::spawn(|| {
        thread::sleep(Duration::from_secs(30));
        eprintln!("runtime system_translate integration tests hung past safety deadline");
        exit(1);
    });

    let tests: &[(&str, fn())] = &[
        (
            "shipped_catalog_lists_system_translate_only_on_macos_with_translate_capability",
            shipped_catalog_lists_system_translate_only_on_macos_with_translate_capability,
        ),
        (
            "check_llm_model_and_language_pairs_route_through_system_translate_protocol",
            check_llm_model_and_language_pairs_route_through_system_translate_protocol,
        ),
        (
            "old_macos_is_rejected_before_spawning_system_translate_and_system_llm_helpers",
            old_macos_is_rejected_before_spawning_system_translate_and_system_llm_helpers,
        ),
    ];

    let mut failed = 0;
    for (name, test) in tests {
        let passed = catch_unwind(test).is_ok();
        println!("test {name} ... {}", if passed { "ok" } else { "FAILED" });
        failed += usize::from(!passed);
    }
    println!("{} passed, {failed} failed", tests.len() - failed);
    if failed == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
