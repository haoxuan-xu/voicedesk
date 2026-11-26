use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use dictation_types::{Language, ModelDescriptor, ModelId, ModelKind, PlatformTarget, ProviderId};
use engine_worker::{
    SystemSpeechAssetProgress, SystemSpeechAssetState, SystemSpeechAssetStatus,
    SystemSpeechLocaleStatus,
};
use serde_json::json;

use super::*;

fn sample_system_model() -> ModelDescriptor {
    ModelDescriptor {
        id: ModelId::new("system-speech"),
        name: "System Speech Recognition".to_owned(),
        kind: ModelKind::Asr,
        engine: ProviderId::new("system-speech"),
        group: None,
        license: None,
        capabilities: Vec::new(),
        recommended_for: Vec::new(),
        files: Vec::new(),
        provided_by_system: true,
        runs_in_cloud: false,
        named_paths: Vec::new(),
        engine_settings: vec![
            ("sampleRateHz".to_owned(), "16000".to_owned()),
            ("languageMixing".to_owned(), "one".to_owned()),
            ("locale.zh-CN".to_owned(), "zh_CN".to_owned()),
            ("locale.zh-Hans".to_owned(), "zh_CN".to_owned()),
            ("locale.ja-JP".to_owned(), "ja_JP".to_owned()),
        ],
        supported_platforms: vec![PlatformTarget::MacosArm64],
        supported_languages: ["zh-CN", "ja-JP"]
            .iter()
            .map(|code| Language::parse(code).unwrap())
            .collect(),
    }
}

#[test]
fn plans_deduplicated_locale_queries_and_assembles_views_in_user_order() {
    let model = sample_system_model();
    let languages = vec![
        "zh-CN".to_owned(),
        "zh-Hans".to_owned(),
        "ja-JP".to_owned(),
        "sw".to_owned(),
    ];
    let (mapped, unique) = plan_locale_queries(&model, &languages);
    assert_eq!(unique, vec!["zh_CN", "ja_JP"]);

    let status = SystemSpeechAssetStatus {
        available: true,
        max_reserved_locales: 2,
        reserved_locales: vec!["zh_CN".to_owned()],
        locales: vec![
            SystemSpeechLocaleStatus {
                locale: "zh_CN".to_owned(),
                resolved_locale: Some("zh_CN".to_owned()),
                state: SystemSpeechAssetState::Installed,
                reserved: true,
            },
            SystemSpeechLocaleStatus {
                locale: "ja_JP".to_owned(),
                resolved_locale: Some("ja_JP".to_owned()),
                state: SystemSpeechAssetState::Downloadable,
                reserved: false,
            },
        ],
    };

    let view = assemble_assets_view(&mapped, &status);
    assert_eq!(
        serde_json::to_value(&view).unwrap(),
        json!({
            "available": true,
            "maxReservedLocales": 2,
            "reservedLocales": ["zh_CN"],
            "items": [
                {"language": "zh-CN", "locale": "zh_CN", "state": "installed", "reserved": true},
                {"language": "zh-Hans", "locale": "zh_CN", "state": "installed", "reserved": true},
                {"language": "ja-JP", "locale": "ja_JP", "state": "downloadable", "reserved": false},
                {"language": "sw", "locale": null, "state": "unsupported", "reserved": false},
            ]
        })
    );
}

#[test]
fn unavailable_view_and_progress_view_serialize_with_expected_camel_case_keys() {
    let unavailable = SystemSpeechAssetsView::unavailable(&["en-US".to_owned()]);
    assert_eq!(
        serde_json::to_value(&unavailable).unwrap(),
        json!({
            "available": false,
            "maxReservedLocales": 0,
            "reservedLocales": [],
            "items": [
                {"language": "en-US", "locale": null, "state": "unsupported", "reserved": false}
            ]
        })
    );

    let progress = SystemSpeechAssetProgressView::from_progress(
        "system-speech",
        &SystemSpeechAssetProgress {
            locale: "ja_JP".to_owned(),
            completed_units: 1,
            total_units: 2,
            percent: Some(2),
            indeterminate: false,
        },
    );
    assert_eq!(
        serde_json::to_value(&progress).unwrap(),
        json!({
            "model": "system-speech",
            "locale": "ja_JP",
            "completedUnits": 1,
            "totalUnits": 2,
            "percent": 2,
            "indeterminate": false
        })
    );
}

#[test]
fn query_result_propagates_asr_engine_failure_and_treats_only_unsupported_as_unavailable() {
    let model = sample_system_model();
    let languages = vec!["zh-CN".to_owned()];
    let (mapped, _) = plan_locale_queries(&model, &languages);

    let unsupported = map_query_result(
        &mapped,
        &languages,
        Err(AppError::unsupported("requires newer OS")),
    )
    .expect("unsupported maps to unavailable view");
    assert!(!unsupported.available);

    let unsupported_os = map_query_result(
        &mapped,
        &languages,
        Err(AppError::system_speech_unsupported_os_version(
            "requires newer macOS",
        )),
    )
    .expect("unsupported OS version maps to unavailable view");
    assert!(!unsupported_os.available);

    let crashed = map_query_result(
        &mapped,
        &languages,
        Err(AppError::asr("system speech helper exited unexpectedly")),
    )
    .expect_err("helper crash must surface as an error rather than unavailable");
    assert_eq!(
        serde_json::to_value(&crashed).unwrap(),
        json!({ "reason": "asrEngine", "permission": null })
    );
}

fn progress_update(
    completed: u64,
    total: u64,
    percent: Option<u8>,
    indeterminate: bool,
) -> SystemSpeechAssetProgress {
    SystemSpeechAssetProgress {
        locale: "ja_JP".to_owned(),
        completed_units: completed,
        total_units: total,
        percent,
        indeterminate,
    }
}

#[test]
fn progress_throttle_delivers_final_in_window_update_without_waiting_for_install_to_end() {
    let (tx, rx) = mpsc::channel::<SystemSpeechAssetProgress>();
    let interval = Duration::from_millis(40);

    let outcome = run_with_progress_throttle(
        interval,
        |progress| {
            let _ = tx.send(progress.clone());
        },
        |on_progress| {
            on_progress(&progress_update(10, 100, Some(10), false));
            let first = rx
                .recv_timeout(Duration::from_secs(1))
                .expect("leading update must arrive immediately");
            assert_eq!(first.percent, Some(10));

            on_progress(&progress_update(20, 100, Some(20), false));
            on_progress(&progress_update(35, 100, Some(35), false));
            on_progress(&progress_update(50, 100, Some(50), false));

            let trailing = rx
                .recv_timeout(Duration::from_secs(1))
                .expect("last update in throttle window must be delivered by trailing flush");
            assert_eq!(trailing.percent, Some(50));
            Ok::<_, AppError>(())
        },
    );
    outcome.expect("throttled work succeeds");
    assert!(
        rx.try_recv().is_err(),
        "no extra updates after trailing flush"
    );
}

#[test]
fn progress_throttle_flushes_pending_update_on_success_and_drops_pending_on_failure() {
    let seen = Arc::new(Mutex::new(Vec::<SystemSpeechAssetProgress>::new()));
    let sink = Arc::clone(&seen);
    let (first_tx, first_rx) = mpsc::channel();

    run_with_progress_throttle(
        Duration::from_secs(10),
        |progress| {
            sink.lock().unwrap().push(progress.clone());
            let _ = first_tx.send(());
        },
        |on_progress| {
            on_progress(&progress_update(10, 100, Some(10), false));
            first_rx
                .recv_timeout(Duration::from_secs(1))
                .expect("leading update emitted");
            on_progress(&progress_update(85, 100, Some(85), false));
            Ok::<_, AppError>(())
        },
    )
    .expect("work succeeds");

    let delivered = seen.lock().unwrap();
    assert_eq!(delivered.len(), 2);
    assert_eq!(delivered[0].percent, Some(10));
    assert_eq!(delivered[1].percent, Some(85));
    drop(delivered);

    let failed_seen = Arc::new(Mutex::new(Vec::<SystemSpeechAssetProgress>::new()));
    let failed_sink = Arc::clone(&failed_seen);
    let (f_tx, f_rx) = mpsc::channel();
    let err = run_with_progress_throttle(
        Duration::from_secs(10),
        |progress| {
            failed_sink.lock().unwrap().push(progress.clone());
            let _ = f_tx.send(());
        },
        |on_progress| {
            on_progress(&progress_update(10, 100, Some(10), false));
            f_rx.recv_timeout(Duration::from_secs(1))
                .expect("leading update emitted");
            on_progress(&progress_update(60, 100, Some(60), false));
            Err::<(), AppError>(AppError::cancelled("stopped"))
        },
    )
    .expect_err("cancelled work returns error");
    assert_eq!(err.kind, ErrorKind::Cancelled);
    thread::sleep(Duration::from_millis(20));
    let failed_delivered = failed_seen.lock().unwrap();
    assert_eq!(failed_delivered.len(), 1);
    assert_eq!(failed_delivered[0].percent, Some(10));
}

#[test]
fn progress_throttle_emits_indeterminate_mode_transitions_immediately() {
    let (tx, rx) = mpsc::channel::<SystemSpeechAssetProgress>();

    run_with_progress_throttle(
        Duration::from_secs(10),
        |progress| {
            let _ = tx.send(progress.clone());
        },
        |on_progress| {
            on_progress(&progress_update(0, 100, Some(0), false));
            let first = rx.recv_timeout(Duration::from_secs(1)).unwrap();
            assert!(!first.indeterminate && first.percent == Some(0));

            on_progress(&progress_update(0, 100, None, true));
            let indeterminate = rx
                .recv_timeout(Duration::from_millis(500))
                .expect("transition to indeterminate must bypass throttle window");
            assert!(indeterminate.indeterminate && indeterminate.percent.is_none());

            on_progress(&progress_update(42, 100, Some(42), false));
            let determinate = rx
                .recv_timeout(Duration::from_millis(500))
                .expect("transition back to determinate must bypass throttle window");
            assert!(!determinate.indeterminate && determinate.percent == Some(42));
            Ok::<_, AppError>(())
        },
    )
    .expect("work succeeds");
}
