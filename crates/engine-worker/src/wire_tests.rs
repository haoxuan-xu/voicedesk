use std::collections::{BTreeMap, BTreeSet};

use asr_local::{BackendSpec, LlamaCppSpec, RecognitionTuning, SherpaOnnxSpec};
use dictation_types::{ErrorKind, Language, ModelDescriptor, ModelId, ModelKind, PlatformTarget};

use super::*;

fn model_for(engine: &str) -> ModelDescriptor {
    let model = ModelDescriptor {
        id: ModelId::new(format!("model-for-{engine}")),
        name: format!("Model for {engine}"),
        kind: ModelKind::Asr,
        engine: ProviderId::new(engine),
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
        ],
        supported_platforms: PlatformTarget::ALL.to_vec(),
        supported_languages: vec![Language::parse("is").unwrap()],
    };
    model.validate().unwrap();
    model
}

#[test]
fn load_request_carries_the_engines_configured_execution_provider() {
    let tuning = RecognitionTuning {
        execution_providers: BTreeMap::from([
            ("engine-one".to_owned(), "device-one".to_owned()),
            ("engine-two".to_owned(), "device-two".to_owned()),
        ]),
        ..RecognitionTuning::bundled().unwrap()
    };

    let req_one = LoadRequest::new(&model_for("engine-one"), String::new(), &tuning).unwrap();
    let req_two = LoadRequest::new(&model_for("engine-two"), String::new(), &tuning).unwrap();
    let missing = LoadRequest::new(&model_for("engine-other"), String::new(), &tuning)
        .expect_err("unconfigured engine must fail");

    assert_eq!(req_one.execution_provider, "device-one");
    assert_eq!(req_two.execution_provider, "device-two");
    assert_eq!(missing.kind, ErrorKind::Validation, "{missing}");
    assert!(missing.message.contains("engine-other"), "{missing}");

    let json = serde_json::to_value(&req_one).unwrap();
    let keys: BTreeSet<&str> = json
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    let expected = BTreeSet::from([
        "model",
        "dir",
        "threadShare",
        "executionProvider",
        "loadTimeoutMs",
        "workerParentCheckMs",
    ]);
    assert_eq!(keys, expected);
    assert_eq!(json["executionProvider"], "device-one");
    assert!(
        json["model"].get("runsInCloud").is_none(),
        "non-cloud wire models must omit runsInCloud for strict helper decoders"
    );
}

#[test]
fn load_request_tuning_preserves_host_override_over_bundled_per_engine_defaults() {
    let sherpa = SherpaOnnxSpec::new().engine_id();
    let llama = LlamaCppSpec::new().engine_id();
    let mut tuning = RecognitionTuning::bundled().unwrap();
    tuning
        .execution_providers
        .insert(llama.as_str().to_owned(), "override-device".to_owned());

    let llama_request =
        LoadRequest::new(&model_for(llama.as_str()), String::new(), &tuning).unwrap();
    assert_eq!(llama_request.execution_provider, "override-device");
    let reconstructed = llama_request.tuning();
    assert_eq!(
        reconstructed.execution_provider_for(&llama).unwrap(),
        "override-device"
    );
    let other = reconstructed
        .execution_provider_for(&sherpa)
        .expect_err("reconstructed tuning carries only the loaded engine");
    assert_eq!(other.kind, ErrorKind::Validation, "{other}");
    assert!(other.message.contains(sherpa.as_str()), "{other}");

    let sherpa_request =
        LoadRequest::new(&model_for(sherpa.as_str()), String::new(), &tuning).unwrap();
    let expected_sherpa = tuning.execution_provider_for(&sherpa).unwrap();
    assert_eq!(sherpa_request.execution_provider, expected_sherpa);
    assert_eq!(
        sherpa_request
            .tuning()
            .execution_provider_for(&sherpa)
            .unwrap(),
        expected_sherpa
    );
}

#[test]
fn streaming_requests_and_replies_roundtrip_with_exact_wire_keys() {
    let model = model_for("engine-one");
    let sample_rate_hz: u32 = model
        .engine_setting("sampleRateHz")
        .unwrap()
        .parse()
        .unwrap();
    let partial_min_interval_ms = RecognitionTuning::bundled()
        .unwrap()
        .partial_min_interval_ms;

    let mut opts = AsrOptions::new(Languages::parse("zh-Hans+en").unwrap());
    opts.streaming = true;
    let language = Language::parse("en").unwrap();
    let enabled = Term::new(
        TermId::new("1"),
        "VoiceDeck",
        TermKind::default(),
        language.clone(),
    )
    .unwrap();
    let mut disabled =
        Term::new(TermId::new("2"), "Ignored", TermKind::default(), language).unwrap();
    disabled.enabled = false;
    opts.hotwords = vec![enabled, disabled];

    let start = Request::StartSession(StartSessionRequest::new(
        sample_rate_hz,
        &opts,
        partial_min_interval_ms,
    ));
    let start_json = serde_json::to_value(&start).unwrap();
    assert_eq!(
        start_json["startSession"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([
            "sampleRateHz",
            "languages",
            "hotwords",
            "partialMinIntervalMs"
        ])
    );
    let parsed_start: Request = parse_bytes(start_json.to_string().as_bytes()).unwrap();
    match parsed_start {
        Request::StartSession(req) => {
            assert_eq!(req.sample_rate_hz, sample_rate_hz);
            assert_eq!(req.languages, "zh-Hans+en");
            assert_eq!(req.hotwords, vec!["VoiceDeck"]);
            assert_eq!(req.partial_min_interval_ms, partial_min_interval_ms);
            let rebuilt = req.options().unwrap();
            assert!(rebuilt.streaming);
            assert_eq!(rebuilt.languages.code(), "zh-Hans+en");
            assert_eq!(rebuilt.hotwords.len(), 1);
            assert_eq!(rebuilt.hotwords[0].canonical, "VoiceDeck");
        }
        other => panic!("unexpected parsed start request: {other:?}"),
    }

    let push = Request::PushAudio(PushAudioRequest { samples: 2 });
    let push_json = serde_json::to_value(&push).unwrap();
    assert_eq!(
        push_json,
        serde_json::json!({ "pushAudio": { "samples": 2 } })
    );
    assert!(matches!(
        parse_bytes::<Request>(push_json.to_string().as_bytes()).unwrap(),
        Request::PushAudio(PushAudioRequest { samples: 2 })
    ));

    let finish_json = serde_json::to_value(&Request::FinishSession).unwrap();
    assert_eq!(finish_json, serde_json::json!("finishSession"));
    assert!(matches!(
        parse_bytes::<Request>(finish_json.to_string().as_bytes()).unwrap(),
        Request::FinishSession
    ));

    let cancel_recognise_json = serde_json::to_value(&Request::CancelRecognise).unwrap();
    assert_eq!(cancel_recognise_json, serde_json::json!("cancelRecognise"));
    assert!(matches!(
        parse_bytes::<Request>(cancel_recognise_json.to_string().as_bytes()).unwrap(),
        Request::CancelRecognise
    ));

    let cancel_json = serde_json::to_value(&Request::CancelSession).unwrap();
    assert_eq!(cancel_json, serde_json::json!("cancelSession"));
    assert!(matches!(
        parse_bytes::<Request>(cancel_json.to_string().as_bytes()).unwrap(),
        Request::CancelSession
    ));

    let replies = [
        (
            Reply::TextSegments(vec!["First.".to_owned(), "Second.".to_owned()]),
            serde_json::json!({ "textSegments": ["First.", "Second."] }),
        ),
        (Reply::SessionStarted, serde_json::json!("sessionStarted")),
        (
            Reply::Partial(PartialReply {
                stable_segments: vec!["First.".to_owned()],
                pending: "Second dra".to_owned(),
            }),
            serde_json::json!({
                "partial": {
                    "stableSegments": ["First."],
                    "pending": "Second dra"
                }
            }),
        ),
        (
            Reply::SessionFinished(vec!["First.".to_owned(), "Second.".to_owned()]),
            serde_json::json!({ "sessionFinished": ["First.", "Second."] }),
        ),
        (
            Reply::SessionCancelled,
            serde_json::json!("sessionCancelled"),
        ),
    ];
    for (reply, expected_json) in replies {
        let actual_json = serde_json::to_value(&reply).unwrap();
        assert_eq!(actual_json, expected_json);
        let roundtripped: Reply = parse_bytes(actual_json.to_string().as_bytes()).unwrap();
        assert_eq!(roundtripped, reply);
    }
}

#[test]
fn streaming_wire_messages_reject_unknown_fields() {
    let bad_requests = [
        r#"{"startSession":{"sampleRateHz":16000,"languages":"en","hotwords":[],"partialMinIntervalMs":100,"extra":1}}"#,
        r#"{"pushAudio":{"samples":16,"extra":true}}"#,
        r#""unknownCommand""#,
        r#"{"unknown":{}}"#,
    ];
    for raw in bad_requests {
        assert!(parse_bytes::<Request>(raw.as_bytes()).is_err(), "{raw}");
    }

    let bad_replies = [
        r#"{"partial":{"stableSegments":[],"pending":"","extra":1}}"#,
        r#""unknownReply""#,
        r#"{"assetStatus":{"available":true,"maxReservedLocales":5,"reservedLocales":[],"locales":[],"extra":1}}"#,
        r#"{"assetProgress":{"locale":"ja_JP","completedUnits":0,"totalUnits":0,"percent":null,"indeterminate":true,"extra":1}}"#,
        r#"{"assetInstalled":{"locale":"ja_JP","resolvedLocale":"ja_JP","reservedLocales":[],"maxReservedLocales":5,"extra":1}}"#,
        r#"{"assetReleased":{"locale":"ja_JP","released":true,"reservedLocales":[],"maxReservedLocales":5,"extra":1}}"#,
    ];
    for raw in bad_replies {
        assert!(parse_bytes::<Reply>(raw.as_bytes()).is_err(), "{raw}");
    }
}

#[test]
fn asset_requests_replies_and_error_kinds_roundtrip_with_exact_wire_keys() {
    use crate::wire_assets::{
        AssetStatusRequest, InstallAssetRequest, ReleaseAssetRequest, SystemSpeechAssetInstalled,
        SystemSpeechAssetProgress, SystemSpeechAssetReleased, SystemSpeechAssetState,
        SystemSpeechAssetStatus, SystemSpeechLocaleStatus,
    };

    let bundled = RecognitionTuning::bundled().unwrap();
    let check_ms = bundled.worker_parent_check_ms;
    let poll_ms = bundled.system_speech_assets.progress_poll_ms;
    let zero_indeterminate_ms = bundled.system_speech_assets.zero_progress_indeterminate_ms;
    let status_req = Request::AssetStatus(AssetStatusRequest {
        locales: vec!["en_US".to_owned(), "ja_JP".to_owned()],
        worker_parent_check_ms: check_ms,
    });
    let status_json = serde_json::to_value(&status_req).unwrap();
    assert_eq!(
        status_json,
        serde_json::json!({
            "assetStatus": {
                "locales": ["en_US", "ja_JP"],
                "workerParentCheckMs": check_ms
            }
        })
    );
    match parse_bytes::<Request>(status_json.to_string().as_bytes()).unwrap() {
        Request::AssetStatus(req) => assert_eq!(req.worker_parent_check_ms, check_ms),
        other => panic!("unexpected parsed status request: {other:?}"),
    }

    let install_req = Request::InstallAsset(InstallAssetRequest {
        locale: "ja_JP".to_owned(),
        worker_parent_check_ms: check_ms,
        progress_poll_ms: poll_ms,
        zero_progress_indeterminate_ms: zero_indeterminate_ms,
    });
    let install_json = serde_json::to_value(&install_req).unwrap();
    assert_eq!(
        install_json,
        serde_json::json!({
            "installAsset": {
                "locale": "ja_JP",
                "workerParentCheckMs": check_ms,
                "progressPollMs": poll_ms,
                "zeroProgressIndeterminateMs": zero_indeterminate_ms
            }
        })
    );
    match parse_bytes::<Request>(install_json.to_string().as_bytes()).unwrap() {
        Request::InstallAsset(req) => {
            assert_eq!(req.progress_poll_ms, poll_ms);
            assert_eq!(req.zero_progress_indeterminate_ms, zero_indeterminate_ms);
        }
        other => panic!("unexpected parsed install request: {other:?}"),
    }

    let cancel_json = serde_json::to_value(&Request::CancelAssetInstall).unwrap();
    assert_eq!(cancel_json, serde_json::json!("cancelAssetInstall"));
    assert!(matches!(
        parse_bytes::<Request>(cancel_json.to_string().as_bytes()).unwrap(),
        Request::CancelAssetInstall
    ));

    let release_req = Request::ReleaseAsset(ReleaseAssetRequest {
        locale: "zh_TW".to_owned(),
        worker_parent_check_ms: check_ms,
    });
    let release_json = serde_json::to_value(&release_req).unwrap();
    assert_eq!(
        release_json,
        serde_json::json!({
            "releaseAsset": {
                "locale": "zh_TW",
                "workerParentCheckMs": check_ms
            }
        })
    );
    assert!(matches!(
        parse_bytes::<Request>(release_json.to_string().as_bytes()).unwrap(),
        Request::ReleaseAsset(ReleaseAssetRequest { .. })
    ));

    let replies = [
        (
            Reply::AssetStatus(SystemSpeechAssetStatus {
                available: true,
                max_reserved_locales: 2,
                reserved_locales: vec!["en_US".to_owned()],
                locales: vec![
                    SystemSpeechLocaleStatus {
                        locale: "en_US".to_owned(),
                        resolved_locale: Some("en_US".to_owned()),
                        state: SystemSpeechAssetState::Installed,
                        reserved: true,
                    },
                    SystemSpeechLocaleStatus {
                        locale: "ja_JP".to_owned(),
                        resolved_locale: Some("ja_JP".to_owned()),
                        state: SystemSpeechAssetState::Downloadable,
                        reserved: false,
                    },
                    SystemSpeechLocaleStatus {
                        locale: "xx_ZZ".to_owned(),
                        resolved_locale: None,
                        state: SystemSpeechAssetState::Unsupported,
                        reserved: false,
                    },
                ],
            }),
            serde_json::json!({
                "assetStatus": {
                    "available": true,
                    "maxReservedLocales": 2,
                    "reservedLocales": ["en_US"],
                    "locales": [
                        {"locale": "en_US", "resolvedLocale": "en_US", "state": "installed", "reserved": true},
                        {"locale": "ja_JP", "resolvedLocale": "ja_JP", "state": "downloadable", "reserved": false},
                        {"locale": "xx_ZZ", "resolvedLocale": null, "state": "unsupported", "reserved": false}
                    ]
                }
            }),
        ),
        (
            Reply::AssetProgress(SystemSpeechAssetProgress {
                locale: "ja_JP".to_owned(),
                completed_units: 1,
                total_units: 2,
                percent: Some(2),
                indeterminate: false,
            }),
            serde_json::json!({
                "assetProgress": {
                    "locale": "ja_JP",
                    "completedUnits": 1,
                    "totalUnits": 2,
                    "percent": 2,
                    "indeterminate": false
                }
            }),
        ),
        (
            Reply::AssetInstalled(SystemSpeechAssetInstalled {
                locale: "ja_JP".to_owned(),
                resolved_locale: "ja_JP".to_owned(),
                reserved_locales: vec!["en_US".to_owned(), "ja_JP".to_owned()],
                max_reserved_locales: 2,
            }),
            serde_json::json!({
                "assetInstalled": {
                    "locale": "ja_JP",
                    "resolvedLocale": "ja_JP",
                    "reservedLocales": ["en_US", "ja_JP"],
                    "maxReservedLocales": 2
                }
            }),
        ),
        (
            Reply::AssetInstallCancelled,
            serde_json::json!("assetInstallCancelled"),
        ),
        (
            Reply::AssetReleased(SystemSpeechAssetReleased {
                locale: "zh_TW".to_owned(),
                released: true,
                reserved_locales: vec!["en_US".to_owned()],
                max_reserved_locales: 2,
            }),
            serde_json::json!({
                "assetReleased": {
                    "locale": "zh_TW",
                    "released": true,
                    "reservedLocales": ["en_US"],
                    "maxReservedLocales": 2
                }
            }),
        ),
    ];
    for (reply, expected_json) in replies {
        let actual = serde_json::to_value(&reply).unwrap();
        assert_eq!(actual, expected_json);
        let parsed: Reply = parse_bytes(actual.to_string().as_bytes()).unwrap();
        assert_eq!(parsed, reply);
    }

    for bad_req in [
        r#"{"assetStatus":{"locales":[],"workerParentCheckMs":1000,"extra":true}}"#,
        r#"{"installAsset":{"locale":"ja_JP","workerParentCheckMs":1000,"progressPollMs":250,"zeroProgressIndeterminateMs":2000,"extra":1}}"#,
        r#"{"installAsset":{"locale":"ja_JP","workerParentCheckMs":1000,"progressPollMs":250}}"#,
        r#"{"installAsset":{"locale":"ja_JP","workerParentCheckMs":1000}}"#,
        r#"{"releaseAsset":{"locale":"ja_JP","workerParentCheckMs":1000,"extra":1}}"#,
    ] {
        assert!(
            parse_bytes::<Request>(bad_req.as_bytes()).is_err(),
            "{bad_req}"
        );
    }

    for (error, expected_kind) in [
        (
            AppError::system_speech_asset_missing("asset not installed"),
            "system-speech-asset-missing",
        ),
        (
            AppError::system_speech_quota_full("quota full"),
            "system-speech-quota-full",
        ),
        (
            AppError::unsupported_language_variants("multiple locales"),
            "unsupported-language-variants",
        ),
    ] {
        let wire = WireError::from(&error);
        assert_eq!(wire.kind, expected_kind);
        let roundtripped = AppError::from(wire);
        assert_eq!(roundtripped.kind, error.kind);
        assert_eq!(roundtripped.message, error.message);
    }
}
