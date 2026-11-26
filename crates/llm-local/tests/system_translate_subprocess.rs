//! Integration tests for [`llm_local::SubprocessTranslationEngine`].
//!
//! Launches this test binary itself with `--helper` as a fake system translation subprocess so
//! protocol handling, error mapping, timeouts, cancellation, and process reuse run on every OS.

#[path = "system_translate_subprocess/fake_helper.rs"]
mod fake_helper;

use std::env;
use std::fs;
use std::panic::catch_unwind;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use dictation_api::LlmEngine;
use dictation_types::{
    ErrorKind, Language, LlmCaps, LlmMessage, LlmRequest, ProviderId, TranslationRequest,
};
use llm_local::{
    LanguagePairStatus, LlmLocalConfig, SubprocessCommand, SubprocessTranslationEngine,
    TranslationAvailability, TranslationUnavailableReason, minimum_system_helper_macos_version,
};

const PATIENCE: Duration = Duration::from_secs(10);
static TEMP_COUNTER: AtomicUsize = AtomicUsize::new(1);

fn temp_file(label: &str) -> PathBuf {
    let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = env::temp_dir().join(format!(
        "system-translate-test-{}-{}-{label}",
        std::process::id(),
        seq
    ));
    let _ = fs::remove_file(&path);
    path
}

fn default_config() -> LlmLocalConfig {
    LlmLocalConfig {
        handshake_timeout_ms: 5_000,
        availability_timeout_ms: 5_000,
        idle_timeout_ms: 5_000,
        ..LlmLocalConfig::bundled().unwrap()
    }
}

fn helper_command(mode: &str, marker: Option<&Path>) -> SubprocessCommand {
    let mut args = vec!["--helper".to_owned(), format!("--mode={mode}")];
    if let Some(path) = marker {
        args.push(format!("--marker={}", path.display()));
    }
    SubprocessCommand::new(env::current_exe().expect("test binary path")).with_args(args)
}

fn engine_with(command: SubprocessCommand, config: LlmLocalConfig) -> SubprocessTranslationEngine {
    SubprocessTranslationEngine::new(ProviderId::new("system-translate"), command, config)
        .expect("valid translation engine")
        .with_host_macos_version(Some(minimum_system_helper_macos_version()))
}

fn wait_for_marker(marker: &Path) -> String {
    let started = Instant::now();
    loop {
        if let Ok(content) = fs::read_to_string(marker) {
            let trimmed = content.trim();
            if !trimmed.is_empty() {
                return trimmed.to_owned();
            }
        }
        assert!(
            started.elapsed() < PATIENCE,
            "marker '{}' was never written",
            marker.display()
        );
        thread::sleep(Duration::from_millis(5));
    }
}

fn availability_pairs_and_translation_reuse_helper() {
    let engine = engine_with(helper_command("chatter", None), default_config());
    assert_eq!(engine.id(), ProviderId::new("system-translate"));
    assert_eq!(engine.capabilities(), LlmCaps::new(true, false));

    let availability = engine.check_availability().unwrap();
    assert_eq!(
        availability,
        TranslationAvailability::Available {
            supported_languages: vec![
                "de".to_owned(),
                "en".to_owned(),
                "ja".to_owned(),
                "zh".to_owned(),
            ],
        }
    );

    let pairs = engine
        .check_language_pairs(
            &[
                Language::parse("zh").unwrap(),
                Language::parse("ja").unwrap(),
                Language::parse("en").unwrap(),
                Language::parse("fi").unwrap(),
            ],
            &Language::parse("en").unwrap(),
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

    let first = engine
        .complete_text(
            LlmRequest::new(vec![LlmMessage::user("ignored chat prompt")]).with_translation(
                TranslationRequest {
                    text: "こんにちは".to_owned(),
                    source_language: Some(Language::parse("ja").unwrap()),
                    source_language_candidates: vec![Language::parse("ja").unwrap()],
                    target_language: Language::parse("en").unwrap(),
                },
            ),
        )
        .unwrap();
    let second = engine
        .complete_text(
            LlmRequest::new(vec![LlmMessage::user("ignored")]).with_translation(
                TranslationRequest {
                    text: "Guten Tag".to_owned(),
                    source_language: None,
                    source_language_candidates: vec![
                        Language::parse("de").unwrap(),
                        Language::parse("en").unwrap(),
                    ],
                    target_language: Language::parse("en").unwrap(),
                },
            ),
        )
        .unwrap();
    assert!(first.text.contains("ja->en] こんにちは"), "{}", first.text);
    assert!(second.text.contains("de->en] Guten Tag"), "{}", second.text);
    let pid_a = first.text.split(':').next().unwrap();
    let pid_b = second.text.split(':').next().unwrap();
    assert_eq!(pid_a, pid_b, "helper should stay warm across requests");

    engine.shutdown();
}

fn maps_distinct_error_kinds_and_refuses_non_translation_requests() {
    let engine = engine_with(helper_command("normal", None), default_config());

    let non_translation = engine
        .complete_text(LlmRequest::new(vec![LlmMessage::user("fix typo")]))
        .unwrap_err();
    assert_eq!(non_translation.kind, ErrorKind::Unsupported);

    let missing_pack = engine
        .translate(&TranslationRequest {
            text: "pack-missing".to_owned(),
            source_language: Some(Language::parse("zh").unwrap()),
            source_language_candidates: Vec::new(),
            target_language: Language::parse("en").unwrap(),
        })
        .unwrap_err();
    assert_eq!(
        missing_pack.kind,
        ErrorKind::SystemTranslationLanguagePackMissing
    );

    let unsupported_lang = engine
        .translate(&TranslationRequest {
            text: "unsupported-lang".to_owned(),
            source_language: Some(Language::parse("fi").unwrap()),
            source_language_candidates: Vec::new(),
            target_language: Language::parse("en").unwrap(),
        })
        .unwrap_err();
    assert_eq!(
        unsupported_lang.kind,
        ErrorKind::SystemTranslationUnsupportedLanguage
    );

    let recovered = engine
        .translate(&TranslationRequest {
            text: "Hallo".to_owned(),
            source_language: Some(Language::parse("de").unwrap()),
            source_language_candidates: Vec::new(),
            target_language: Language::parse("en").unwrap(),
        })
        .unwrap();
    assert!(recovered.text.contains("Hallo"));

    let old_os = engine_with(helper_command("unavailable-os", None), default_config());
    assert_eq!(
        old_os.check_availability().unwrap(),
        TranslationAvailability::Unavailable {
            reason: TranslationUnavailableReason::UnsupportedOsVersion,
            detail: Some("requires macOS 26".to_owned()),
        }
    );
    assert_eq!(
        old_os
            .translate(&TranslationRequest {
                text: "Hello".to_owned(),
                source_language: Some(Language::parse("en").unwrap()),
                source_language_candidates: Vec::new(),
                target_language: Language::parse("ja").unwrap(),
            })
            .unwrap_err()
            .kind,
        ErrorKind::SystemTranslationUnsupportedOsVersion
    );
}

fn handles_version_mismatch_timeout_cancellation_and_crash_recovery() {
    let mismatch = engine_with(helper_command("wrong-version", None), default_config());
    assert_eq!(
        mismatch.check_availability().unwrap_err().kind,
        ErrorKind::Unsupported
    );

    let fast_timeout = LlmLocalConfig {
        handshake_timeout_ms: 150,
        availability_timeout_ms: 150,
        idle_timeout_ms: 150,
        ..LlmLocalConfig::bundled().unwrap()
    };
    let timed_out = engine_with(helper_command("hang-handshake", None), fast_timeout);
    assert_eq!(
        timed_out.check_availability().unwrap_err().kind,
        ErrorKind::Timeout
    );

    let cancel_marker = temp_file("cancel");
    let cancellable = Arc::new(engine_with(
        helper_command("hang-translate", Some(&cancel_marker)),
        default_config(),
    ));
    let worker = Arc::clone(&cancellable);
    let handle = thread::spawn(move || {
        worker.translate(&TranslationRequest {
            text: "wait".to_owned(),
            source_language: Some(Language::parse("de").unwrap()),
            source_language_candidates: Vec::new(),
            target_language: Language::parse("en").unwrap(),
        })
    });
    let _pid = wait_for_marker(&cancel_marker);
    cancellable.interrupt();
    let cancel_err = handle.join().unwrap().unwrap_err();
    assert_eq!(cancel_err.kind, ErrorKind::Cancelled);
    let _ = fs::remove_file(&cancel_marker);

    let crash_marker = temp_file("crash");
    let recovering = engine_with(
        helper_command("crash-once", Some(&crash_marker)),
        default_config(),
    );
    let first_err = recovering
        .translate(&TranslationRequest {
            text: "boom".to_owned(),
            source_language: Some(Language::parse("de").unwrap()),
            source_language_candidates: Vec::new(),
            target_language: Language::parse("en").unwrap(),
        })
        .unwrap_err();
    assert_eq!(first_err.kind, ErrorKind::LlmEngine);
    let retry = recovering
        .translate(&TranslationRequest {
            text: "recovered".to_owned(),
            source_language: Some(Language::parse("de").unwrap()),
            source_language_candidates: Vec::new(),
            target_language: Language::parse("en").unwrap(),
        })
        .unwrap();
    assert!(retry.text.contains("recovered"));
    let _ = fs::remove_file(&crash_marker);
}

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--helper") {
        fake_helper::run(&args);
    }

    let cases: &[(&str, fn())] = &[
        (
            "availability_pairs_and_translation_reuse_helper",
            availability_pairs_and_translation_reuse_helper,
        ),
        (
            "maps_distinct_error_kinds_and_refuses_non_translation_requests",
            maps_distinct_error_kinds_and_refuses_non_translation_requests,
        ),
        (
            "handles_version_mismatch_timeout_cancellation_and_crash_recovery",
            handles_version_mismatch_timeout_cancellation_and_crash_recovery,
        ),
    ];

    let mut failed = 0;
    for (name, test_fn) in cases {
        match catch_unwind(test_fn) {
            Ok(()) => println!("test {name} ... ok"),
            Err(_) => {
                eprintln!("test {name} ... FAILED");
                failed += 1;
            }
        }
    }
    println!(
        "{} passed, {failed} failed",
        cases.len().saturating_sub(failed)
    );
    if failed == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
