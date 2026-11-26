use configuration::ProductConfig;
use dictation_types::{AppResult, ErrorKind};
use pipeline::PipelineConfig;
use serde_json::{Value, json};

const PRODUCT_FILE: &str = include_str!("../../../product.conf.json");

fn read(overrides: Value) -> AppResult<PipelineConfig> {
    let mut file: Value = serde_json::from_str(PRODUCT_FILE).expect("JSON");
    file["dictation"]["overrides"] = overrides;
    ProductConfig::from_json(&file.to_string())?.package()
}

#[test]
fn without_overrides_the_package_runs_with_the_values_it_ships() {
    let bundled = PipelineConfig::bundled().unwrap();
    assert_eq!(read(json!({})).unwrap(), bundled);
    assert_eq!(read(json!({ "pipeline": {} })).unwrap(), bundled);
}

#[test]
fn an_override_replaces_only_the_values_it_names() {
    let bundled = PipelineConfig::bundled().unwrap();
    let config = read(json!({
        "pipeline": { "correction": { "timeoutMs": 1500, "skipUnderChars": 0 } }
    }))
    .unwrap();
    assert_eq!(config.correction.timeout_ms, 1500);
    assert_eq!(config.correction.skip_under_chars, 0);
    assert_eq!(
        config.correction.max_change_ratio,
        bundled.correction.max_change_ratio
    );
    assert_eq!(config.mode, bundled.mode);
    assert_eq!(config.partial, bundled.partial);
    assert_eq!(config.continuation, bundled.continuation);

    let config = read(json!({
        "pipeline": { "correction": { "maxChangeRatio": 0.25 } }
    }))
    .unwrap();
    assert_eq!(config.correction.max_change_ratio, 0.25);
    assert_eq!(config.correction.timeout_ms, bundled.correction.timeout_ms);
    assert_eq!(
        config.correction.skip_under_chars,
        bundled.correction.skip_under_chars
    );
    assert_eq!(config.mode, bundled.mode);
    assert_eq!(config.partial, bundled.partial);
    assert_eq!(config.continuation, bundled.continuation);

    let config = read(json!({
        "pipeline": { "mode": { "timeoutMs": 9000 } }
    }))
    .unwrap();
    assert_eq!(config.mode.timeout_ms, 9000);
    assert_eq!(config.correction, bundled.correction);
    assert_eq!(config.partial, bundled.partial);
    assert_eq!(config.continuation, bundled.continuation);

    let config = read(json!({
        "pipeline": { "partial": { "minIntervalMs": 0, "pollIntervalMs": 25, "aheadIntervalMs": 500 } }
    }))
    .unwrap();
    assert_eq!(config.partial.min_interval_ms, 0);
    assert_eq!(config.partial.poll_interval_ms, 25);
    assert_eq!(config.partial.ahead_interval_ms, 500);
    assert_eq!(config.correction, bundled.correction);
    assert_eq!(config.mode, bundled.mode);
    assert_eq!(config.continuation, bundled.continuation);

    let config = read(json!({
        "pipeline": { "continuation": { "spaceWindowMs": 12000 } }
    }))
    .unwrap();
    assert_eq!(config.continuation.space_window_ms, 12000);
    assert_eq!(config.correction, bundled.correction);
    assert_eq!(config.mode, bundled.mode);
    assert_eq!(config.partial, bundled.partial);
}

#[test]
fn an_override_the_package_does_not_have_or_cannot_run_with_is_refused() {
    let cases = [
        (
            "dictation.overrides.pipeline.correction.prompt",
            json!({ "pipeline": { "correction": { "prompt": "built-in" } } }),
        ),
        (
            "dictation.overrides.pipeline.mode.prompt",
            json!({ "pipeline": { "mode": { "prompt": "built-in" } } }),
        ),
        (
            "dictation.overrides.pipeline",
            json!({ "pipeline": { "correction": { "timeoutMs": 0 } } }),
        ),
        (
            "dictation.overrides.pipeline",
            json!({ "pipeline": { "mode": { "timeoutMs": 0 } } }),
        ),
        (
            "dictation.overrides.pipeline",
            json!({ "pipeline": { "correction": { "maxChangeRatio": 0.0 } } }),
        ),
        (
            "dictation.overrides.pipeline",
            json!({ "pipeline": { "correction": { "maxChangeRatio": 1.5 } } }),
        ),
        (
            "dictation.overrides.pipeline",
            json!({ "pipeline": { "correction": { "skipUnderChars": -1 } } }),
        ),
        (
            "dictation.overrides.pipeline",
            json!({ "pipeline": { "partial": { "pollIntervalMs": 0 } } }),
        ),
        (
            "dictation.overrides.pipeline",
            json!({ "pipeline": { "partial": { "minIntervalMs": -1 } } }),
        ),
        (
            "dictation.overrides.pipeline",
            json!({ "pipeline": { "partial": { "aheadIntervalMs": -1 } } }),
        ),
        (
            "dictation.overrides.pipeline.partial.unknown",
            json!({ "pipeline": { "partial": { "unknown": 10 } } }),
        ),
        (
            "dictation.overrides.pipeline",
            json!({ "pipeline": { "continuation": { "spaceWindowMs": -1 } } }),
        ),
        (
            "dictation.overrides.pipeline.continuation.unknown",
            json!({ "pipeline": { "continuation": { "unknown": 10 } } }),
        ),
    ];
    for (place, overrides) in cases {
        match read(overrides.clone()) {
            Ok(_) => panic!("the overrides {overrides} were accepted"),
            Err(err) => {
                assert_eq!(err.kind, ErrorKind::Validation, "{overrides}: {err}");
                assert!(err.message.contains(place), "{overrides}: {err}");
            }
        }
    }
}

#[test]
fn non_object_json_shapes_are_refused() {
    for raw in [
        "[]",
        r#"{"correction": [5000, 0.4, 4]}"#,
        r#"{"correction": {"timeoutMs": 5000, "maxChangeRatio": 0.4, "skipUnderChars": 4}, "mode": [15000], "partial": {"minIntervalMs": 100, "pollIntervalMs": 50, "aheadIntervalMs": 750}, "continuation": {"spaceWindowMs": 30000}}"#,
        r#"{"correction": {"timeoutMs": 5000, "maxChangeRatio": 0.4, "skipUnderChars": 4}, "mode": null, "partial": {"minIntervalMs": 100, "pollIntervalMs": 50, "aheadIntervalMs": 750}, "continuation": {"spaceWindowMs": 30000}}"#,
        r#"{"correction": {"timeoutMs": 5000, "maxChangeRatio": 0.4, "skipUnderChars": 4}, "mode": {"timeoutMs": 15000, "streamIdleTimeoutMs": 30000, "streamMaxDurationMs": 120000}, "partial": [100, 50, 750], "continuation": {"spaceWindowMs": 30000}}"#,
        r#"{"correction": {"timeoutMs": 5000, "maxChangeRatio": 0.4, "skipUnderChars": 4}, "mode": {"timeoutMs": 15000, "streamIdleTimeoutMs": 30000, "streamMaxDurationMs": 120000}, "partial": {"minIntervalMs": 100, "pollIntervalMs": 50, "aheadIntervalMs": 750}, "continuation": [30000]}"#,
    ] {
        let err = PipelineConfig::from_json(raw).expect_err(raw);
        assert_eq!(err.kind, ErrorKind::Validation, "{raw}: {err}");
    }
}

#[test]
fn omitting_mode_partial_or_continuation_group_in_direct_json_is_refused() {
    let err = PipelineConfig::from_json(
        r#"{"correction": {"timeoutMs": 4200, "maxChangeRatio": 0.3, "skipUnderChars": 2, "maxChunkChars": 220}, "partial": {"minIntervalMs": 100, "pollIntervalMs": 50, "aheadIntervalMs": 750}, "continuation": {"spaceWindowMs": 30000}}"#,
    )
    .expect_err("missing mode group must be refused");
    assert_eq!(err.kind, ErrorKind::Validation);
    assert!(err.message.contains("mode"), "{err}");

    let err = PipelineConfig::from_json(
        r#"{"correction": {"timeoutMs": 4200, "maxChangeRatio": 0.3, "skipUnderChars": 2, "maxChunkChars": 220}, "mode": {"timeoutMs": 15000, "streamIdleTimeoutMs": 30000, "streamMaxDurationMs": 120000, "maxChunkChars": 220}, "continuation": {"spaceWindowMs": 30000}}"#,
    )
    .expect_err("missing partial group must be refused");
    assert_eq!(err.kind, ErrorKind::Validation);
    assert!(err.message.contains("partial"), "{err}");

    let err = PipelineConfig::from_json(
        r#"{"correction": {"timeoutMs": 4200, "maxChangeRatio": 0.3, "skipUnderChars": 2, "maxChunkChars": 220}, "mode": {"timeoutMs": 15000, "streamIdleTimeoutMs": 30000, "streamMaxDurationMs": 120000, "maxChunkChars": 220}, "partial": {"minIntervalMs": 100, "pollIntervalMs": 50, "aheadIntervalMs": 750}}"#,
    )
    .expect_err("missing continuation group must be refused");
    assert_eq!(err.kind, ErrorKind::Validation);
    assert!(err.message.contains("continuation"), "{err}");
}
