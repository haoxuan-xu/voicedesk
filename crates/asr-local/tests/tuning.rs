use std::collections::BTreeMap;
use std::thread::available_parallelism;
use std::time::Duration;

use asr_local::{
    DiarizationTuning, RecognitionTimeoutTuning, RecognitionTuning, SystemSpeechAssetTuning,
};
use dictation_types::{ErrorKind, ProviderId};

fn tuning(thread_share: f32, execution_provider: &str) -> RecognitionTuning {
    RecognitionTuning {
        thread_share,
        execution_providers: BTreeMap::from([(
            "engine-one".to_owned(),
            execution_provider.to_owned(),
        )]),
        load_timeout_ms: 60_000,
        recognition_timeout: RecognitionTimeoutTuning {
            base_ms: 15_000,
            audio_multiplier: 3.0,
            max_ms: 300_000,
            cancel_grace_ms: 1_500,
        },
        worker_parent_check_ms: 1_000,
        partial_min_interval_ms: 100,
        system_speech_assets: SystemSpeechAssetTuning {
            query_timeout_ms: 30_000,
            release_timeout_ms: 30_000,
            install_timeout_ms: 1_800_000,
            cancel_grace_ms: 1_500,
            progress_poll_ms: 250,
            zero_progress_indeterminate_ms: 2_000,
        },
        diarization: DiarizationTuning {
            cluster_threshold: 0.5,
            min_duration_on_secs: 0.3,
            min_duration_off_secs: 0.5,
        },
    }
}

fn assert_refused(tuning: RecognitionTuning) {
    match tuning.validate() {
        Ok(()) => panic!("{tuning:?} was accepted"),
        Err(err) => assert_eq!(err.kind, ErrorKind::Validation, "{tuning:?}: {err}"),
    }
}

#[test]
fn a_thread_share_of_zero_or_less_is_refused() {
    for share in [0.0, -0.0, -0.01, -1.0, f32::NEG_INFINITY] {
        assert_refused(tuning(share, "test-processor"));
    }
}

#[test]
fn a_thread_share_above_one_is_refused() {
    for share in [1.000_001, 1.5, 2.0, 100.0, f32::INFINITY] {
        assert_refused(tuning(share, "test-processor"));
    }
}

#[test]
fn a_thread_share_that_is_not_a_number_is_refused() {
    assert_refused(tuning(f32::NAN, "test-processor"));
}

#[test]
fn an_empty_execution_provider_is_refused() {
    for blank in ["", " ", "\t\n"] {
        assert_refused(tuning(0.5, blank));
    }
}

#[test]
fn an_execution_provider_with_control_characters_is_refused() {
    for name in [
        "test\0processor",
        "test-processor\0",
        "\0",
        "test\nprocessor",
        "test-processor\n",
        "test\rprocessor",
        "test\u{1b}processor",
        "test\u{7f}processor",
        "test\u{85}processor",
    ] {
        assert_refused(tuning(0.5, name));
    }
}

#[test]
fn shares_above_zero_up_to_one_are_accepted() {
    for share in [f32::MIN_POSITIVE, 0.001, 0.25, 0.5, 0.999, 1.0] {
        tuning(share, "test-processor")
            .validate()
            .unwrap_or_else(|err| panic!("{share} was refused: {err}"));
    }
}

#[test]
fn any_named_execution_provider_is_accepted() {
    for name in ["test-processor", "graphics", "x"] {
        tuning(0.5, name).validate().expect("accepted");
    }
}

#[test]
fn an_empty_execution_providers_map_is_refused() {
    let mut candidate = tuning(0.5, "test-processor");
    candidate.execution_providers.clear();
    assert_refused(candidate);
}

#[test]
fn per_engine_execution_provider_returns_matching_engine_and_rejects_missing() {
    let mut candidate = tuning(0.5, "device-one");
    candidate
        .execution_providers
        .insert("engine-two".to_owned(), "device-two".to_owned());
    candidate.validate().expect("valid");

    assert_eq!(
        candidate
            .execution_provider_for(&ProviderId::new("engine-one"))
            .unwrap(),
        "device-one"
    );
    assert_eq!(
        candidate
            .execution_provider_for(&ProviderId::new("engine-two"))
            .unwrap(),
        "device-two"
    );
    let err = candidate
        .execution_provider_for(&ProviderId::new("engine-three"))
        .expect_err("unconfigured engine must fail");
    assert_eq!(err.kind, ErrorKind::Validation, "{err}");
    assert!(err.message.contains("engine-three"), "{err}");
}

#[test]
fn invalid_per_engine_execution_providers_are_refused() {
    for bad_engine in ["", " ", " engine-one", "engine-one ", "engine\none", "e\0"] {
        let mut candidate = tuning(0.5, "device-one");
        candidate
            .execution_providers
            .insert(bad_engine.to_owned(), "device-two".to_owned());
        assert_refused(candidate);
    }
    for bad_provider in ["", " ", "\t\n", "dev\0ice", "dev\nice", "dev\u{1b}ice"] {
        let mut candidate = tuning(0.5, "device-one");
        candidate
            .execution_providers
            .insert("engine-two".to_owned(), bad_provider.to_owned());
        assert_refused(candidate);
    }
}

#[test]
fn the_thread_count_is_at_least_one_and_at_most_the_logical_processors() {
    let processors = available_parallelism().expect("the machine says").get();
    for share in [f32::MIN_POSITIVE, 0.001, 0.1, 0.25, 0.5, 0.75, 0.999, 1.0] {
        let threads = tuning(share, "test-processor").threads();
        assert!(threads >= 1, "share {share} gives {threads} threads");
        assert!(
            threads <= processors,
            "share {share} gives {threads} threads on {processors} processors"
        );
    }
}

#[test]
fn a_full_share_uses_every_logical_processor() {
    let processors = available_parallelism().expect("the machine says").get();
    assert_eq!(tuning(1.0, "test-processor").threads(), processors);
}

#[test]
fn a_larger_share_never_gives_fewer_threads() {
    let mut previous = 0;
    for step in 1..=100 {
        let threads = tuning(step as f32 / 100.0, "test-processor").threads();
        assert!(threads >= previous, "share {step}% gives fewer threads");
        previous = threads;
    }
}

#[test]
fn invalid_diarization_tuning_values_are_refused() {
    let base = tuning(0.5, "test-processor");
    for threshold in [0.0, -0.0, -0.5, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let mut candidate = base.clone();
        candidate.diarization.cluster_threshold = threshold;
        assert_refused(candidate);
    }
    for duration in [-0.01, -1.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let mut on = base.clone();
        on.diarization.min_duration_on_secs = duration;
        assert_refused(on);

        let mut off = base.clone();
        off.diarization.min_duration_off_secs = duration;
        assert_refused(off);
    }
}

#[test]
fn zero_diarization_durations_are_accepted() {
    let mut candidate = tuning(0.5, "test-processor");
    candidate.diarization.min_duration_on_secs = 0.0;
    candidate.diarization.min_duration_off_secs = 0.0;
    candidate.validate().expect("zero durations are valid");
}

#[test]
fn zero_partial_min_interval_disables_throttling_and_is_accepted() {
    let mut candidate = tuning(0.5, "test-processor");
    candidate.partial_min_interval_ms = 0;
    candidate
        .validate()
        .expect("zero interval disables throttling");
}

#[test]
fn recognition_timeout_validates_bounds_and_scales_with_audio_length() {
    let base = tuning(0.5, "test-processor");
    let rt = &base.recognition_timeout;
    assert_eq!(
        rt.limit_for_samples(0, 16_000),
        Duration::from_millis(15_000)
    );
    assert_eq!(
        rt.limit_for_samples(16_000 * 5, 16_000),
        Duration::from_millis(30_000)
    );
    assert_eq!(
        rt.limit_for_samples(16_000 * 600, 16_000),
        Duration::from_millis(300_000)
    );

    let mut bad_base = base.clone();
    bad_base.recognition_timeout.base_ms = 0;
    assert_refused(bad_base);

    let mut bad_max = base.clone();
    bad_max.recognition_timeout.max_ms = bad_max.recognition_timeout.base_ms - 1;
    assert_refused(bad_max);

    let mut bad_grace = base.clone();
    bad_grace.recognition_timeout.cancel_grace_ms = 0;
    assert_refused(bad_grace);

    for bad_mult in [-0.1, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let mut candidate = base.clone();
        candidate.recognition_timeout.audio_multiplier = bad_mult;
        assert_refused(candidate);
    }
}

#[test]
fn system_speech_asset_tuning_rejects_zero_values() {
    let base = tuning(0.5, "test-processor");
    for mutate in [
        (|t: &mut RecognitionTuning| t.system_speech_assets.query_timeout_ms = 0)
            as fn(&mut RecognitionTuning),
        |t| t.system_speech_assets.release_timeout_ms = 0,
        |t| t.system_speech_assets.install_timeout_ms = 0,
        |t| t.system_speech_assets.cancel_grace_ms = 0,
        |t| t.system_speech_assets.progress_poll_ms = 0,
        |t| t.system_speech_assets.zero_progress_indeterminate_ms = 0,
    ] {
        let mut candidate = base.clone();
        mutate(&mut candidate);
        assert_refused(candidate);
    }
}
