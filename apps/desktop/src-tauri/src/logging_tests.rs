use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use tauri_plugin_log::RotationStrategy;

use super::{LOG_FILE_NAME, LoggingConfig, build_builder_for_folder, sanitize_log_message};

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "voicedeck-logging-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn rotation_strategy_preserves_total_file_cap_without_underflow() {
    let keep_one = LoggingConfig {
        max_file_size_bytes: 1_024,
        max_files: 1,
    };
    assert!(matches!(
        keep_one.rotation_strategy(),
        RotationStrategy::KeepOne
    ));

    let keep_five = LoggingConfig {
        max_file_size_bytes: 1_024,
        max_files: 5,
    };
    assert!(matches!(
        keep_five.rotation_strategy(),
        RotationStrategy::KeepSome(4)
    ));
}

#[test]
fn sanitize_log_message_redacts_signed_urls_credentials_and_line_breaks() {
    let raw = "download failed for https://user:pass@cdn.example.invalid/weights/model.gguf?signature=SIG_SECRET_99&token=TOK_88#frag\nAuthorization: Bearer eyJhbGciOiJIUzI1NiJ9.secret\nheader Token auth_token_77 api_key=MY_API_KEY_55 sk-proj-SECRET_KEY_123456";
    let clean = sanitize_log_message(raw);

    assert!(!clean.contains('\n'), "must stay single line: {clean}");
    assert!(!clean.contains('\r'), "must stay single line: {clean}");
    assert!(clean.contains("https://cdn.example.invalid/weights/model.gguf?[REDACTED]"));
    for forbidden in [
        "user:pass",
        "signature=SIG_SECRET_99",
        "SIG_SECRET_99",
        "TOK_88",
        "eyJhbGciOiJIUzI1NiJ9",
        "auth_token_77",
        "MY_API_KEY_55",
        "SECRET_KEY_123456",
    ] {
        assert!(
            !clean.contains(forbidden),
            "sanitized log leaked '{forbidden}': {clean}"
        );
    }
}

#[test]
fn sanitize_log_message_keeps_plain_dictation_summary_intact() {
    let summary = "dictation completed at_ms=1795544906066 mode=dictation engine=sherpa-onnx model=sense-voice-small-int8 fallback=true primary_failure=timeout insert=clipboard-fallback timings=model_load=45ms,asr=210ms,clean=1ms,insert=12ms,total=270ms";
    assert_eq!(sanitize_log_message(summary), summary);
}

#[test]
fn sanitize_log_message_redacts_quoted_json_secret_keys() {
    let raw = r#"payload {"api_key":"abc-secret-123","x-api-key": "def-secret-456",'token': 'ghi-secret-789',"authorization": "Bearer jkl-secret-000","secret": "mno-secret-111"}"#;
    let clean = sanitize_log_message(raw);

    for forbidden in [
        "abc-secret-123",
        "def-secret-456",
        "ghi-secret-789",
        "jkl-secret-000",
        "mno-secret-111",
    ] {
        assert!(
            !clean.contains(forbidden),
            "sanitized JSON log leaked '{forbidden}': {clean}"
        );
    }
}

#[test]
fn plugin_writes_sanitized_logs_rotates_by_size_and_enforces_max_files() {
    let dir = TempDir::new("rotation");
    let config = LoggingConfig {
        max_file_size_bytes: 256,
        max_files: 3,
    };
    let app = tauri::test::mock_app();
    let (_plugin, _max_level, logger) = build_builder_for_folder(&config, dir.0.clone())
        .split(app.handle())
        .expect("build log plugin logger");

    let emit = |level: log::Level, target: &str, text: &str| {
        logger.log(
            &log::Record::builder()
                .args(format_args!("{text}"))
                .level(level)
                .target(target)
                .build(),
        );
        logger.flush();
    };

    for index in 0..20 {
        emit(
            log::Level::Info,
            "voicedeck::dictation",
            &format!(
                "dictation completed at_ms={} mode=dictation engine=sherpa-onnx model=sense-voice fallback=false primary_failure=none insert=paste-with-clipboard-restore timings=asr=120ms,total=130ms seq={index}",
                1_795_544_900_000u64 + index
            ),
        );
    }
    emit(
        log::Level::Error,
        "model_store",
        "download failed at https://cdn.example.invalid/file.gguf?signature=TOPSECRET_SIG_777 using Bearer secret_tok_888",
    );

    let files: Vec<PathBuf> = fs::read_dir(&dir.0)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("log"))
        .collect();
    assert!(
        files.iter().any(
            |p| p.file_name().and_then(|n| n.to_str()) == Some(&format!("{LOG_FILE_NAME}.log"))
        ),
        "active log file {LOG_FILE_NAME}.log must exist: {files:?}"
    );
    assert!(
        files.len() > 1,
        "expected size-based rotation to archive at least one file: {files:?}"
    );
    assert!(
        files.len() <= config.max_files,
        "total log files ({}) must not exceed configured max_files ({}): {files:?}",
        files.len(),
        config.max_files
    );

    let mut all_contents = String::new();
    for path in &files {
        all_contents.push_str(&fs::read_to_string(path).unwrap());
    }
    let summary_line = all_contents
        .lines()
        .find(|line| line.contains("[INFO][voicedeck::dictation] dictation completed "))
        .expect("formatted info dictation summary line must exist in rotated log files");
    assert!(
        summary_line.starts_with('[') && summary_line.contains("][INFO][voicedeck::dictation] "),
        "unexpected formatted log line: {summary_line}"
    );
    assert!(all_contents.contains("https://cdn.example.invalid/file.gguf?[REDACTED]"));
    assert!(!all_contents.contains("TOPSECRET_SIG_777"));
    assert!(!all_contents.contains("secret_tok_888"));
}

#[test]
fn resolved_os_log_file_path_matches_bundle_identifier() {
    use tauri::Manager;

    let conf: serde_json::Value =
        serde_json::from_str(include_str!("../tauri.conf.json")).expect("valid tauri.conf.json");
    let identifier = conf["identifier"]
        .as_str()
        .expect("bundle identifier in tauri.conf.json");
    assert_eq!(identifier, "dev.haoxuan.voicedeck");

    let app = tauri::test::mock_app();
    let log_dir = app.path().app_log_dir().expect("resolve OS log directory");
    let log_path = log_dir.join(format!("{LOG_FILE_NAME}.log"));
    let path_str = log_path.to_string_lossy();
    assert!(
        path_str.ends_with(&format!("{LOG_FILE_NAME}.log")),
        "unexpected log path: {path_str}"
    );
    #[cfg(target_os = "macos")]
    assert!(
        path_str.contains("/Library/Logs/"),
        "macOS log path must sit under ~/Library/Logs/: {path_str}"
    );
}
