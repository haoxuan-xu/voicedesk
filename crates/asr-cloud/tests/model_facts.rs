#[allow(dead_code)]
mod support;

use asr_cloud::{AudioEncoding, ProtocolKind, capabilities_of, parse_model_spec};
use dictation_types::{ErrorKind, LanguageMixing, Languages, ModelKind};
use support::{
    dashscope_catalog_entry, deepgram_catalog_entry, entry_of_kind, sample_catalog_entry,
    with_setting,
};

const SAMPLE_ENDPOINT: &str = "wss://stt-rt.soniox.com/transcribe-websocket";
const DEEPGRAM_ENDPOINT: &str = "wss://api.deepgram.com/v1/listen";
const DASHSCOPE_ENDPOINT: &str = "wss://dashscope.aliyuncs.com/api-ws/v1/inference";

#[test]
fn parses_valid_cloud_catalog_entry_and_capabilities() {
    let model = sample_catalog_entry(SAMPLE_ENDPOINT);
    let spec = parse_model_spec(&model).expect("valid cloud catalog entry");

    assert_eq!(spec.protocol, ProtocolKind::TokenStreamWs);
    assert_eq!(spec.endpoint, SAMPLE_ENDPOINT);
    assert_eq!(spec.secret_key, "soniox.api_key");
    assert_eq!(spec.remote_model, "stt-rt-v6");
    assert_eq!(spec.audio_encoding, AudioEncoding::PcmS16Le);
    assert_eq!(spec.language_hints_strict, None);
    assert_eq!(spec.max_context_chars, None);
    assert_eq!(spec.max_context_terms, None);
    assert_eq!(spec.punctuate, None);
    assert_eq!(spec.smart_format, None);

    assert!(!spec.caps.operates_locally);
    assert!(spec.caps.supports_streaming);
    assert!(spec.caps.supports_batch);
    assert_eq!(spec.caps.sample_rate_hz, 16_000);
    assert_eq!(spec.caps.max_duration_secs, Some(18_000));
    assert_eq!(
        spec.caps.language_mixing,
        LanguageMixing::Mixed {
            max_languages: None
        }
    );
    assert!(spec.caps.supports_hotwords);
    assert!(spec.caps.supports_per_segment_language);
    assert_eq!(capabilities_of(&model).unwrap(), spec.caps);
}

#[test]
fn maps_language_hints_in_user_order_deduplicated_with_optional_overrides() {
    let model = sample_catalog_entry(SAMPLE_ENDPOINT);
    let spec = parse_model_spec(&model).unwrap();

    let langs = Languages::parse("ja+zh-Hans+zh-Hant+fil+en-US").unwrap();
    assert_eq!(
        spec.language_codes.hint_codes(&langs),
        vec!["ja", "zh", "tl", "en"]
    );
}

#[test]
fn supports_all_raw_pcm_encodings_and_optional_settings() {
    for (name, expected) in [
        ("pcm_s16le", AudioEncoding::PcmS16Le),
        ("pcm_s16be", AudioEncoding::PcmS16Be),
        ("pcm_f32le", AudioEncoding::PcmF32Le),
        ("pcm_f32be", AudioEncoding::PcmF32Be),
    ] {
        let model = with_setting(
            sample_catalog_entry(SAMPLE_ENDPOINT),
            "audioFormat",
            Some(name),
        );
        let spec = parse_model_spec(&model).unwrap();
        assert_eq!(spec.audio_encoding, expected);
    }

    let model = with_setting(
        with_setting(
            with_setting(
                with_setting(
                    with_setting(
                        sample_catalog_entry(SAMPLE_ENDPOINT),
                        "languageHintsStrict",
                        Some("true"),
                    ),
                    "maxContextChars",
                    Some("8000"),
                ),
                "maxContextTerms",
                Some("100"),
            ),
            "punctuate",
            Some("true"),
        ),
        "smartFormat",
        Some("false"),
    );
    let spec = parse_model_spec(&model).unwrap();
    assert_eq!(spec.language_hints_strict, Some(true));
    assert_eq!(spec.max_context_chars, Some(8_000));
    assert_eq!(spec.max_context_terms, Some(100));
    assert_eq!(spec.punctuate, Some(true));
    assert_eq!(spec.smart_format, Some(false));
}

#[test]
fn rejects_missing_or_invalid_required_settings() {
    let base = sample_catalog_entry(SAMPLE_ENDPOINT);

    for required in [
        "protocol",
        "endpoint",
        "secretKey",
        "remoteModel",
        "audioFormat",
        "sampleRateHz",
        "languageMixing",
    ] {
        let missing = with_setting(base.clone(), required, None);
        let err = parse_model_spec(&missing).expect_err(required);
        assert_eq!(err.kind, ErrorKind::Validation, "{required}: {err}");
    }

    let invalid_cases = [
        ("protocol", "unknown-protocol"),
        ("endpoint", "https://stt-rt.soniox.com/transcribe-websocket"),
        ("endpoint", "not-a-url"),
        ("endpoint", "wss://"),
        ("secretKey", "   "),
        ("remoteModel", ""),
        ("audioFormat", "mp3"),
        ("sampleRateHz", "0"),
        ("languageMixing", "bilingual"),
        ("supportsHotwords", "yes"),
        ("supportsPerSegmentLanguage", "1"),
        ("languageHintsStrict", "strict"),
        ("maxContextChars", "0"),
        ("maxContextTerms", "0"),
        ("punctuate", "yes"),
        ("smartFormat", "1"),
    ];
    for (key, value) in invalid_cases {
        let bad = with_setting(base.clone(), key, Some(value));
        let err = parse_model_spec(&bad).expect_err(&format!("{key}={value}"));
        assert_eq!(err.kind, ErrorKind::Validation, "{key}={value}: {err}");
    }

    let bad_lang_code = with_setting(base.clone(), "languageCode.not_a_tag_123456789", Some("xx"));
    assert_eq!(
        parse_model_spec(&bad_lang_code).unwrap_err().kind,
        ErrorKind::Validation
    );
    let empty_lang_code = with_setting(base, "languageCode.en", Some("  "));
    assert_eq!(
        parse_model_spec(&empty_lang_code).unwrap_err().kind,
        ErrorKind::Validation
    );

    let non_asr = entry_of_kind(
        ModelKind::Llm,
        "other",
        "provider",
        &["en"],
        &[("sampleRateHz", "16000"), ("languageMixing", "one")],
    );
    assert_eq!(
        capabilities_of(&non_asr).unwrap_err().kind,
        ErrorKind::Validation
    );
}

#[test]
fn parses_query_stream_catalog_entry_and_validates_supported_pcm_encodings() {
    let model = deepgram_catalog_entry(DEEPGRAM_ENDPOINT);
    let spec = parse_model_spec(&model).expect("valid query-stream catalog entry");

    assert_eq!(spec.protocol, ProtocolKind::QueryStreamWs);
    assert_eq!(spec.protocol.as_str(), "query-stream-ws");
    assert_eq!(spec.endpoint, DEEPGRAM_ENDPOINT);
    assert_eq!(spec.secret_key, "deepgram.api_key");
    assert_eq!(spec.remote_model, "nova-3");
    assert_eq!(spec.audio_encoding, AudioEncoding::PcmS16Le);
    assert!(spec.caps.supports_streaming);
    assert!(spec.caps.supports_hotwords);
    assert!(spec.caps.supports_per_segment_language);

    let f32_model = with_setting(model.clone(), "audioFormat", Some("pcm_f32le"));
    assert_eq!(
        parse_model_spec(&f32_model).unwrap().audio_encoding,
        AudioEncoding::PcmF32Le
    );

    for unsupported in ["pcm_s16be", "pcm_f32be"] {
        let bad = with_setting(model.clone(), "audioFormat", Some(unsupported));
        let err = parse_model_spec(&bad).expect_err(unsupported);
        assert_eq!(err.kind, ErrorKind::Validation, "{unsupported}: {err}");
    }
}

#[test]
fn parses_task_duplex_catalog_entry_and_restricts_encoding_to_pcm_s16le() {
    let model = dashscope_catalog_entry(DASHSCOPE_ENDPOINT);
    let spec = parse_model_spec(&model).expect("valid task-duplex catalog entry");

    assert_eq!(spec.protocol, ProtocolKind::TaskDuplexWs);
    assert_eq!(spec.protocol.as_str(), "task-duplex-ws");
    assert_eq!(spec.endpoint, DASHSCOPE_ENDPOINT);
    assert_eq!(spec.secret_key, "dashscope.api_key");
    assert_eq!(spec.remote_model, "qwen-audio-3.1-asr-flash-streaming");
    assert_eq!(spec.audio_encoding, AudioEncoding::PcmS16Le);
    assert_eq!(
        spec.caps.language_mixing,
        LanguageMixing::Mixed {
            max_languages: Some(4)
        }
    );
    assert!(spec.caps.supports_streaming);
    assert!(spec.caps.supports_hotwords);

    for unsupported in ["pcm_s16be", "pcm_f32le", "pcm_f32be"] {
        let bad = with_setting(model.clone(), "audioFormat", Some(unsupported));
        let err = parse_model_spec(&bad).expect_err(unsupported);
        assert_eq!(err.kind, ErrorKind::Validation, "{unsupported}: {err}");
    }
}

#[test]
fn validate_provider_checks_protocol_and_all_regions_and_rejects_embedded_credentials() {
    use asr_cloud::{provider_capabilities_of, validate_provider};
    use dictation_types::{
        CloudAsrProviderDescriptor, CloudAsrRegion, Language, PlatformTarget, ProviderId,
    };

    let provider = CloudAsrProviderDescriptor {
        id: ProviderId::new("regional-provider"),
        name: "Regional Provider".to_owned(),
        protocol: "task-duplex-ws".to_owned(),
        secret_key: "cloud_asr.regional-provider.api_key".to_owned(),
        legacy_secret_keys: Vec::new(),
        legacy_models: Vec::new(),
        endpoint: None,
        regions: vec![
            CloudAsrRegion {
                id: "region-a".to_owned(),
                name: "Region A".to_owned(),
                localized_names: Vec::new(),
                endpoint: "wss://a.example.invalid/ws".to_owned(),
                secret_key: Some("cloud_asr.regional-provider.a.api_key".to_owned()),
            },
            CloudAsrRegion {
                id: "region-b".to_owned(),
                name: "Region B".to_owned(),
                localized_names: Vec::new(),
                endpoint: "wss://b.example.invalid/ws".to_owned(),
                secret_key: None,
            },
        ],
        preset_models: vec!["stream-1".to_owned()],
        engine_settings: vec![
            ("audioFormat".to_owned(), "pcm_s16le".to_owned()),
            ("sampleRateHz".to_owned(), "16000".to_owned()),
            ("languageMixing".to_owned(), "mixed".to_owned()),
            ("supportsHotwords".to_owned(), "true".to_owned()),
        ],
        supported_platforms: vec![PlatformTarget::MacosArm64],
        supported_languages: vec![Language::parse("en").unwrap()],
    };

    let spec = validate_provider(&provider).expect("valid regional provider");
    assert_eq!(spec.protocol, ProtocolKind::TaskDuplexWs);
    assert_eq!(spec.secret_key, "cloud_asr.regional-provider.a.api_key");
    let region_b_spec = parse_model_spec(
        &provider
            .to_model_descriptor("stream-1", Some("region-b"), None)
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        region_b_spec.secret_key,
        "cloud_asr.regional-provider.api_key"
    );
    let caps = provider_capabilities_of(&provider).expect("provider capabilities");
    assert!(caps.supports_hotwords);

    let embedded_cred = with_setting(
        sample_catalog_entry(SAMPLE_ENDPOINT),
        "endpoint",
        Some("wss://user:pass@speech.example.invalid/ws"),
    );
    assert_eq!(
        parse_model_spec(&embedded_cred).unwrap_err().kind,
        ErrorKind::Validation
    );
}
