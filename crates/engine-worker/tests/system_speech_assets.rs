//! Cross-platform end-to-end tests for the system speech asset client protocol (status query,
//! progress streaming, cancellation roundtrip, quota-full error, and reservation release).
//!
//! Launches this test binary itself as a fake helper controlled by `FAKE_ASSET_HELPER_MODE`.

use std::env;
use std::io::{self, BufRead, BufReader, Write};
use std::panic::catch_unwind;
use std::process::{ExitCode, exit};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use asr_local::SystemSpeechAssetTuning;
use dictation_types::{CancelToken, ErrorKind};
use engine_worker::{
    SystemSpeechAssetProgress, SystemSpeechAssetState, WorkerCommand,
    install_system_speech_asset_for_macos_version, minimum_system_helper_macos_version,
    query_system_speech_assets_for_macos_version, release_system_speech_asset_for_macos_version,
};
use serde_json::{Value, json};

const MODE_ENV: &str = "FAKE_ASSET_HELPER_MODE";
const REPLY_MARK: &str = "engine-worker-reply ";

fn write_reply(value: &Value) {
    let mut out = io::stdout().lock();
    writeln!(out, "{REPLY_MARK}{value}").expect("write reply");
    out.flush().expect("flush reply");
}

fn run_fake_helper(mode: &str) -> ExitCode {
    let stdin = io::stdin();
    let mut reader = BufReader::new(stdin.lock());
    let mut line = String::new();
    if reader.read_line(&mut line).unwrap_or(0) == 0 {
        return ExitCode::SUCCESS;
    }
    let req: Value = serde_json::from_str(line.trim()).expect("valid request JSON");

    match mode {
        "status" => {
            let locales = req["assetStatus"]["locales"]
                .as_array()
                .expect("assetStatus.locales array");
            let entries: Vec<Value> = locales
                .iter()
                .map(|item| match item.as_str().unwrap() {
                    "en_US" => json!({
                        "locale": "en_US",
                        "resolvedLocale": "en_US",
                        "state": "installed",
                        "reserved": true
                    }),
                    "ja_JP" => json!({
                        "locale": "ja_JP",
                        "resolvedLocale": "ja_JP",
                        "state": "downloadable",
                        "reserved": false
                    }),
                    "fr_FR" => json!({
                        "locale": "fr_FR",
                        "resolvedLocale": "fr_FR",
                        "state": "downloading",
                        "reserved": false
                    }),
                    other => json!({
                        "locale": other,
                        "resolvedLocale": null,
                        "state": "unsupported",
                        "reserved": false
                    }),
                })
                .collect();
            write_reply(&json!({
                "assetStatus": {
                    "available": true,
                    "maxReservedLocales": 5,
                    "reservedLocales": ["en_US", "zh_CN"],
                    "locales": entries
                }
            }));
        }
        "install-ok" => {
            let locale = req["installAsset"]["locale"].as_str().unwrap();
            let poll_ms = req["installAsset"]["progressPollMs"]
                .as_u64()
                .expect("installAsset.progressPollMs u64");
            let zero_indeterminate_ms = req["installAsset"]["zeroProgressIndeterminateMs"]
                .as_u64()
                .expect("installAsset.zeroProgressIndeterminateMs u64");
            write_reply(&json!({
                "assetProgress": {
                    "locale": locale,
                    "completedUnits": poll_ms,
                    "totalUnits": zero_indeterminate_ms,
                    "percent": null,
                    "indeterminate": true
                }
            }));
            write_reply(&json!({
                "assetProgress": {
                    "locale": locale,
                    "completedUnits": 50,
                    "totalUnits": 100,
                    "percent": 50,
                    "indeterminate": false
                }
            }));
            write_reply(&json!({
                "assetInstalled": {
                    "locale": locale,
                    "resolvedLocale": locale,
                    "reservedLocales": ["en_US", locale],
                    "maxReservedLocales": 5
                }
            }));
        }
        "install-quota-full" => {
            write_reply(&json!({
                "failed": {
                    "kind": "system-speech-quota-full",
                    "message": "Too many allocated locales, 5 maximum.",
                    "retryable": false
                }
            }));
        }
        "install-cancel" => {
            let locale = req["installAsset"]["locale"].as_str().unwrap();
            write_reply(&json!({
                "assetProgress": {
                    "locale": locale,
                    "completedUnits": 0,
                    "totalUnits": 0,
                    "percent": null,
                    "indeterminate": true
                }
            }));
            let mut next = String::new();
            if reader.read_line(&mut next).unwrap_or(0) > 0 {
                let cmd: Value = serde_json::from_str(next.trim()).expect("valid cancel JSON");
                assert_eq!(cmd, json!("cancelAssetInstall"));
                write_reply(&json!("assetInstallCancelled"));
            }
        }
        "status-hang" | "release-hang" => loop {
            thread::sleep(Duration::from_secs(60));
        },
        "install-hang" => {
            let locale = req["installAsset"]["locale"].as_str().unwrap();
            write_reply(&json!({
                "assetProgress": {
                    "locale": locale,
                    "completedUnits": 0,
                    "totalUnits": 0,
                    "percent": null,
                    "indeterminate": true
                }
            }));
            loop {
                thread::sleep(Duration::from_secs(60));
            }
        }
        "install-cancel-hang" => {
            let locale = req["installAsset"]["locale"].as_str().unwrap();
            write_reply(&json!({
                "assetProgress": {
                    "locale": locale,
                    "completedUnits": 0,
                    "totalUnits": 0,
                    "percent": null,
                    "indeterminate": true
                }
            }));
            let mut next = String::new();
            let _ = reader.read_line(&mut next);
            loop {
                thread::sleep(Duration::from_secs(60));
            }
        }
        "release-ok" => {
            let locale = req["releaseAsset"]["locale"].as_str().unwrap();
            write_reply(&json!({
                "assetReleased": {
                    "locale": locale,
                    "released": true,
                    "reservedLocales": ["en_US"],
                    "maxReservedLocales": 5
                }
            }));
        }
        other => panic!("unknown fake helper mode '{other}'"),
    }

    ExitCode::SUCCESS
}

fn self_command() -> WorkerCommand {
    WorkerCommand::new(env::current_exe().expect("current test executable"))
}

fn default_tuning() -> SystemSpeechAssetTuning {
    SystemSpeechAssetTuning {
        query_timeout_ms: 5_000,
        release_timeout_ms: 5_000,
        install_timeout_ms: 5_000,
        cancel_grace_ms: 300,
        progress_poll_ms: 175,
        zero_progress_indeterminate_ms: 2_000,
    }
}

fn with_mode<T>(mode: &str, run: impl FnOnce() -> T) -> T {
    // SAFETY: `harness = false` runs every test sequentially on one thread in this binary.
    unsafe { env::set_var(MODE_ENV, mode) };
    let out = run();
    unsafe { env::remove_var(MODE_ENV) };
    out
}

fn query_assets(
    locales: &[String],
    tuning: &SystemSpeechAssetTuning,
) -> dictation_types::AppResult<engine_worker::SystemSpeechAssetStatus> {
    query_system_speech_assets_for_macos_version(
        &self_command(),
        locales,
        1_000,
        tuning,
        Some(minimum_system_helper_macos_version()),
    )
}

fn install_asset(
    locale: &str,
    tuning: &SystemSpeechAssetTuning,
    on_progress: &dyn Fn(&SystemSpeechAssetProgress),
    cancel: &CancelToken,
) -> dictation_types::AppResult<engine_worker::SystemSpeechAssetInstalled> {
    install_system_speech_asset_for_macos_version(
        &self_command(),
        locale,
        1_000,
        tuning,
        on_progress,
        cancel,
        Some(minimum_system_helper_macos_version()),
    )
}

fn release_asset(
    locale: &str,
    tuning: &SystemSpeechAssetTuning,
) -> dictation_types::AppResult<engine_worker::SystemSpeechAssetReleased> {
    release_system_speech_asset_for_macos_version(
        &self_command(),
        locale,
        1_000,
        tuning,
        Some(minimum_system_helper_macos_version()),
    )
}

fn test_query_status_maps_every_state_and_reservation_metadata() {
    let status = with_mode("status", || {
        query_assets(
            &[
                "en_US".to_owned(),
                "ja_JP".to_owned(),
                "fr_FR".to_owned(),
                "xx_ZZ".to_owned(),
            ],
            &default_tuning(),
        )
        .expect("query succeeds")
    });
    assert!(status.available);
    assert_eq!(status.max_reserved_locales, 5);
    assert_eq!(status.reserved_locales, vec!["en_US", "zh_CN"]);
    assert_eq!(status.locales.len(), 4);
    assert_eq!(status.locales[0].state, SystemSpeechAssetState::Installed);
    assert!(status.locales[0].reserved);
    assert_eq!(
        status.locales[1].state,
        SystemSpeechAssetState::Downloadable
    );
    assert!(!status.locales[1].reserved);
    assert_eq!(status.locales[2].state, SystemSpeechAssetState::Downloading);
    assert_eq!(status.locales[3].state, SystemSpeechAssetState::Unsupported);
    assert_eq!(status.locales[3].resolved_locale, None);
}

fn test_install_streams_indeterminate_and_determinate_progress_then_finishes() {
    let seen = Arc::new(Mutex::new(Vec::<SystemSpeechAssetProgress>::new()));
    let sink = Arc::clone(&seen);
    let tuning = default_tuning();
    let installed = with_mode("install-ok", || {
        install_asset(
            "ja_JP",
            &tuning,
            &move |progress| sink.lock().unwrap().push(progress.clone()),
            &CancelToken::new(),
        )
        .expect("install succeeds")
    });

    assert_eq!(installed.locale, "ja_JP");
    assert_eq!(installed.resolved_locale, "ja_JP");
    assert_eq!(installed.reserved_locales, vec!["en_US", "ja_JP"]);
    assert_eq!(installed.max_reserved_locales, 5);

    let updates = seen.lock().unwrap();
    assert_eq!(updates.len(), 2);
    assert!(updates[0].indeterminate);
    assert_eq!(updates[0].completed_units, tuning.progress_poll_ms);
    assert_eq!(
        updates[0].total_units,
        tuning.zero_progress_indeterminate_ms
    );
    assert_eq!(updates[0].percent, None);
    assert!(!updates[1].indeterminate);
    assert_eq!(updates[1].percent, Some(50));
}

fn test_install_propagates_quota_full_error_kind() {
    let err = with_mode("install-quota-full", || {
        install_asset("ja_JP", &default_tuning(), &|_| {}, &CancelToken::new())
            .expect_err("quota full must fail")
    });
    assert_eq!(err.kind, ErrorKind::SystemSpeechQuotaFull, "{err}");
}

fn test_install_sends_cancel_request_and_returns_cancelled() {
    let cancel = CancelToken::new();
    let cancel_on_progress = cancel.clone();
    let err = with_mode("install-cancel", || {
        install_asset(
            "ja_JP",
            &default_tuning(),
            &move |_| {
                let token = cancel_on_progress.clone();
                thread::spawn(move || {
                    thread::sleep(Duration::from_millis(10));
                    token.cancel();
                });
            },
            &cancel,
        )
        .expect_err("cancelled install must return Cancelled")
    });
    assert_eq!(err.kind, ErrorKind::Cancelled, "{err}");
}

fn test_release_returns_updated_reservations() {
    let released = with_mode("release-ok", || {
        release_asset("zh_TW", &default_tuning()).expect("release succeeds")
    });
    assert_eq!(released.locale, "zh_TW");
    assert!(released.released);
    assert_eq!(released.reserved_locales, vec!["en_US"]);
    assert_eq!(released.max_reserved_locales, 5);
}

fn assert_times_out<T: Send + 'static>(
    label: &str,
    min_ms: u64,
    work: impl FnOnce() -> dictation_types::AppResult<T> + Send + 'static,
) {
    let started = Instant::now();
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let _ = tx.send(work());
    });
    let outcome = rx
        .recv_timeout(Duration::from_secs(3))
        .unwrap_or_else(|_| panic!("{label} must time out"));
    let err = outcome.err().expect("hung operation must return Timeout");
    assert_eq!(err.kind, ErrorKind::Timeout, "{label}: {err}");
    assert!(started.elapsed() >= Duration::from_millis(min_ms));
}

fn test_query_status_times_out_and_kills_hung_helper() {
    let tuning = SystemSpeechAssetTuning {
        query_timeout_ms: 200,
        ..default_tuning()
    };
    assert_times_out("hung asset status query", 200, move || {
        with_mode("status-hang", || {
            query_assets(&["en_US".to_owned()], &tuning)
        })
    });
}

fn test_release_times_out_and_kills_hung_helper() {
    let tuning = SystemSpeechAssetTuning {
        release_timeout_ms: 200,
        ..default_tuning()
    };
    assert_times_out("hung asset release", 200, move || {
        with_mode("release-hang", || release_asset("zh_TW", &tuning))
    });
}

fn test_install_times_out_and_kills_hung_helper() {
    let tuning = SystemSpeechAssetTuning {
        install_timeout_ms: 250,
        ..default_tuning()
    };
    assert_times_out("hung asset install", 250, move || {
        with_mode("install-hang", || {
            install_asset("ja_JP", &tuning, &|_| {}, &CancelToken::new())
        })
    });
}

fn test_install_cancel_kills_unresponsive_helper_after_grace_period() {
    let tuning = SystemSpeechAssetTuning {
        install_timeout_ms: 10_000,
        cancel_grace_ms: 250,
        ..default_tuning()
    };
    let cancel = CancelToken::new();
    let cancel_on_progress = cancel.clone();
    let cancelled_at = Arc::new(Mutex::new(None::<Instant>));
    let mark_cancel = Arc::clone(&cancelled_at);
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let out = with_mode("install-cancel-hang", || {
            install_asset(
                "ja_JP",
                &tuning,
                &move |_| {
                    *mark_cancel.lock().unwrap() = Some(Instant::now());
                    cancel_on_progress.cancel();
                },
                &cancel,
            )
        });
        let _ = tx.send(out);
    });
    let outcome = rx
        .recv_timeout(Duration::from_secs(3))
        .expect("cancelling an unresponsive install helper must not hang forever");
    let err = outcome.expect_err("cancelled install must fail with Cancelled");
    assert_eq!(err.kind, ErrorKind::Cancelled, "{err}");
    let since_cancel = cancelled_at
        .lock()
        .unwrap()
        .expect("progress arrived before cancel")
        .elapsed();
    assert!(
        since_cancel >= Duration::from_millis(250),
        "must wait the cancel grace period before killing the helper"
    );
}

fn main() {
    if let Ok(mode) = env::var(MODE_ENV) {
        exit(if run_fake_helper(&mode) == ExitCode::SUCCESS {
            0
        } else {
            1
        });
    }

    let tests: &[(&str, fn())] = &[
        (
            "test_query_status_maps_every_state_and_reservation_metadata",
            test_query_status_maps_every_state_and_reservation_metadata,
        ),
        (
            "test_install_streams_indeterminate_and_determinate_progress_then_finishes",
            test_install_streams_indeterminate_and_determinate_progress_then_finishes,
        ),
        (
            "test_install_propagates_quota_full_error_kind",
            test_install_propagates_quota_full_error_kind,
        ),
        (
            "test_install_sends_cancel_request_and_returns_cancelled",
            test_install_sends_cancel_request_and_returns_cancelled,
        ),
        (
            "test_release_returns_updated_reservations",
            test_release_returns_updated_reservations,
        ),
        (
            "test_query_status_times_out_and_kills_hung_helper",
            test_query_status_times_out_and_kills_hung_helper,
        ),
        (
            "test_release_times_out_and_kills_hung_helper",
            test_release_times_out_and_kills_hung_helper,
        ),
        (
            "test_install_times_out_and_kills_hung_helper",
            test_install_times_out_and_kills_hung_helper,
        ),
        (
            "test_install_cancel_kills_unresponsive_helper_after_grace_period",
            test_install_cancel_kills_unresponsive_helper_after_grace_period,
        ),
    ];

    let mut failed = 0usize;
    for (name, body) in tests {
        match catch_unwind(*body) {
            Ok(()) => println!("test {name} ... ok"),
            Err(_) => {
                eprintln!("test {name} ... FAILED");
                failed += 1;
            }
        }
    }
    println!("{} passed, {} failed", tests.len() - failed, failed);
    if failed > 0 {
        exit(1);
    }
}
