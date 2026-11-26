use asr_local::{BackendSpec, LlamaCppSpec, RecognitionTuning, SherpaOnnxSpec};
use configuration::ProductConfig;
use dictation_types::{AppResult, ErrorKind};
use serde_json::{Value, json};

const PRODUCT_FILE: &str = include_str!("../../../product.conf.json");

fn read(overrides: Value, layers: &[&str]) -> AppResult<RecognitionTuning> {
    let mut file: Value = serde_json::from_str(PRODUCT_FILE).expect("JSON");
    file["dictation"]["overrides"] = overrides;
    ProductConfig::from_layers(&file.to_string(), layers)?.package()
}

fn assert_refused_at(place: &str, overrides: Value) {
    match read(overrides.clone(), &[]) {
        Ok(_) => panic!("the overrides {overrides} were accepted"),
        Err(err) => {
            assert_eq!(err.kind, ErrorKind::Validation, "{overrides}: {err}");
            assert!(err.message.contains(place), "{overrides}: {err}");
        }
    }
}

#[test]
fn without_overrides_the_package_runs_with_the_values_it_ships() {
    let bundled = RecognitionTuning::bundled().unwrap();
    assert_eq!(read(json!({}), &[]).unwrap(), bundled);
    assert_eq!(read(json!({ "asr-local": {} }), &[]).unwrap(), bundled);
}

fn current_platform() -> &'static str {
    std::env::consts::OS
}

fn another_desktop_platform() -> &'static str {
    if current_platform() == "macos" {
        "windows"
    } else {
        "macos"
    }
}

#[test]
fn an_override_replaces_only_the_value_it_names() {
    let reference = RecognitionTuning::bundled().unwrap();
    let config = read(json!({ "asr-local": { "threadShare": 0.125 } }), &[]).unwrap();
    assert_eq!(
        config,
        RecognitionTuning {
            thread_share: 0.125,
            ..reference.clone()
        }
    );
    let platform = current_platform();
    let other_platform = another_desktop_platform();
    let llama = LlamaCppSpec::new().engine_id();
    let sherpa = SherpaOnnxSpec::new().engine_id();
    let config = read(
        json!({ "asr-local": { "executionProviders": { platform: { llama.as_str(): "provider-one" } } } }),
        &[],
    )
    .unwrap();
    assert_eq!(
        config.execution_provider_for(&llama).unwrap(),
        "provider-one"
    );
    assert_eq!(
        config.execution_provider_for(&sherpa).unwrap(),
        reference.execution_provider_for(&sherpa).unwrap()
    );

    let config = read(
        json!({ "asr-local": { "executionProviders": { platform: { sherpa.as_str(): "provider-two" } } } }),
        &[],
    )
    .unwrap();
    assert_eq!(
        config.execution_provider_for(&sherpa).unwrap(),
        "provider-two"
    );
    assert_eq!(
        config.execution_provider_for(&llama).unwrap(),
        reference.execution_provider_for(&llama).unwrap()
    );

    let config = read(
        json!({ "asr-local": { "executionProviders": { other_platform: { llama.as_str(): "other-device" } } } }),
        &[],
    )
    .unwrap();
    assert_eq!(config, reference);

    let config = read(json!({ "asr-local": { "partialMinIntervalMs": 250 } }), &[]).unwrap();
    assert_eq!(
        config,
        RecognitionTuning {
            partial_min_interval_ms: 250,
            ..reference.clone()
        }
    );

    let config = read(
        json!({ "asr-local": { "diarization": { "clusterThreshold": 0.65 } } }),
        &[],
    )
    .unwrap();
    assert_eq!(config.diarization.cluster_threshold, 0.65);
    assert_eq!(
        config.diarization.min_duration_on_secs,
        reference.diarization.min_duration_on_secs
    );
    assert_eq!(
        config.diarization.min_duration_off_secs,
        reference.diarization.min_duration_off_secs
    );

    let config = read(
        json!({ "asr-local": { "recognitionTimeout": { "baseMs": 20000, "cancelGraceMs": 2500 } } }),
        &[],
    )
    .unwrap();
    assert_eq!(config.recognition_timeout.base_ms, 20_000);
    assert_eq!(config.recognition_timeout.cancel_grace_ms, 2_500);
    assert_eq!(
        config.recognition_timeout.audio_multiplier,
        reference.recognition_timeout.audio_multiplier
    );
    assert_eq!(
        config.recognition_timeout.max_ms,
        reference.recognition_timeout.max_ms
    );

    let config = read(
        json!({
            "asr-local": {
                "systemSpeechAssets": {
                    "queryTimeoutMs": 12000,
                    "progressPollMs": 500,
                    "zeroProgressIndeterminateMs": 3500
                }
            }
        }),
        &[],
    )
    .unwrap();
    assert_eq!(config.system_speech_assets.query_timeout_ms, 12_000);
    assert_eq!(config.system_speech_assets.progress_poll_ms, 500);
    assert_eq!(
        config.system_speech_assets.zero_progress_indeterminate_ms,
        3_500
    );
    assert_eq!(
        config.system_speech_assets.release_timeout_ms,
        reference.system_speech_assets.release_timeout_ms
    );
    assert_eq!(
        config.system_speech_assets.install_timeout_ms,
        reference.system_speech_assets.install_timeout_ms
    );
    assert_eq!(
        config.system_speech_assets.cancel_grace_ms,
        reference.system_speech_assets.cancel_grace_ms
    );
}

#[test]
fn a_value_a_later_layer_does_not_mention_keeps_what_an_earlier_one_gave_it() {
    let platform = current_platform();
    let llama = LlamaCppSpec::new().engine_id();
    let sherpa = SherpaOnnxSpec::new().engine_id();
    let later = json!({
        "asr-local": {
            "threadShare": 0.125,
            "executionProviders": { platform: { sherpa.as_str(): "provider-two" } }
        }
    })
    .to_string();
    let config = read(
        json!({
            "asr-local": {
                "executionProviders": { platform: { llama.as_str(): "provider-one" } }
            }
        }),
        &[&later],
    )
    .unwrap();
    assert_eq!(config.thread_share, 0.125);
    assert_eq!(
        config.execution_provider_for(&llama).unwrap(),
        "provider-one"
    );
    assert_eq!(
        config.execution_provider_for(&sherpa).unwrap(),
        "provider-two"
    );
}

#[test]
fn an_override_the_package_does_not_have_or_cannot_run_with_is_refused() {
    let platform = current_platform();
    let other_platform = another_desktop_platform();
    let llama = LlamaCppSpec::new().engine_id();
    let unknown_engine_place =
        format!("dictation.overrides.asr-local.executionProviders.{platform}.unknown-engine");
    let platform_place = format!("dictation.overrides.asr-local.executionProviders.{platform}");
    let cases = [
        (
            "dictation.overrides.asr-local.threadCount".to_owned(),
            json!({ "asr-local": { "threadCount": 4 } }),
        ),
        (
            "dictation.overrides.asr-local.executionProvider".to_owned(),
            json!({ "asr-local": { "executionProvider": "provider-one" } }),
        ),
        (
            "dictation.overrides.asr-local.executionProviders.unknown-platform".to_owned(),
            json!({ "asr-local": { "executionProviders": { "unknown-platform": { llama.as_str(): "gpu" } } } }),
        ),
        (
            unknown_engine_place,
            json!({ "asr-local": { "executionProviders": { platform: { "unknown-engine": "gpu" } } } }),
        ),
        (
            "dictation.overrides.asr-local.executionProviders".to_owned(),
            json!({ "asr-local": { "executionProviders": "provider-one" } }),
        ),
        (
            platform_place.clone(),
            json!({ "asr-local": { "executionProviders": { platform: "provider-one" } } }),
        ),
        (
            platform_place,
            json!({ "asr-local": { "executionProviders": { platform: { llama.as_str(): 3 } } } }),
        ),
        (
            "dictation.overrides.asr-local".to_owned(),
            json!({ "asr-local": { "executionProviders": { platform: { llama.as_str(): " " } } } }),
        ),
        (
            "dictation.overrides.asr-local".to_owned(),
            json!({ "asr-local": { "executionProviders": { other_platform: { llama.as_str(): " " } } } }),
        ),
        (
            "dictation.overrides.asr-local.threadShare".to_owned(),
            json!({ "asr-local": { "threadShare": "half" } }),
        ),
        (
            "dictation.overrides.asr-local".to_owned(),
            json!({ "asr-local": { "threadShare": 1.5 } }),
        ),
        (
            "dictation.overrides.asr-local.partialMinIntervalMs".to_owned(),
            json!({ "asr-local": { "partialMinIntervalMs": "fast" } }),
        ),
        (
            "dictation.overrides.asr-local".to_owned(),
            json!({ "asr-local": { "partialMinIntervalMs": -1 } }),
        ),
        (
            "dictation.overrides.asr-local.systemSpeechDetection".to_owned(),
            json!({ "asr-local": { "systemSpeechDetection": { "maxParallelLocales": 2 } } }),
        ),
    ];
    for (place, overrides) in cases {
        assert_refused_at(&place, overrides);
    }
}
