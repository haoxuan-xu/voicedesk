mod support;

use std::str::FromStr;

use dictation_types::{
    AsrEngineKind, CloudAsrProviderDescriptor, CloudAsrRegion, ErrorKind, LegacyCloudAsrModel,
    ModelId, ModelKind, PlatformTarget, ProviderId,
};
use support::lang;

fn sample_provider() -> CloudAsrProviderDescriptor {
    CloudAsrProviderDescriptor {
        id: ProviderId::new("provider-a"),
        name: "Provider A".to_owned(),
        protocol: "token-stream-ws".to_owned(),
        secret_key: "cloud_asr.provider-a.api_key".to_owned(),
        legacy_secret_keys: vec!["provider-a.api_key".to_owned()],
        legacy_models: vec![LegacyCloudAsrModel {
            id: ModelId::new("provider-a-v1"),
            remote_model: "v1-rt".to_owned(),
            region: None,
            legacy_secret_key: Some("provider-a.api_key".to_owned()),
        }],
        endpoint: Some("wss://speech.example.invalid/ws".to_owned()),
        regions: Vec::new(),
        preset_models: vec!["v1-rt".to_owned(), "v2-rt".to_owned()],
        engine_settings: vec![
            ("audioFormat".to_owned(), "pcm_s16le".to_owned()),
            ("sampleRateHz".to_owned(), "16000".to_owned()),
            ("languageMixing".to_owned(), "mixed".to_owned()),
        ],
        supported_platforms: vec![PlatformTarget::MacosArm64, PlatformTarget::LinuxX64],
        supported_languages: vec![lang("en"), lang("ja")],
    }
}

fn multi_region_provider() -> CloudAsrProviderDescriptor {
    CloudAsrProviderDescriptor {
        id: ProviderId::new("provider-regional"),
        name: "Regional Provider".to_owned(),
        protocol: "task-duplex-ws".to_owned(),
        secret_key: "cloud_asr.provider-regional.api_key".to_owned(),
        legacy_secret_keys: vec![
            "regional.east.api_key".to_owned(),
            "regional.west.api_key".to_owned(),
        ],
        legacy_models: vec![
            LegacyCloudAsrModel {
                id: ModelId::new("regional-east-v1"),
                remote_model: "stream-v1".to_owned(),
                region: Some("east".to_owned()),
                legacy_secret_key: Some("regional.east.api_key".to_owned()),
            },
            LegacyCloudAsrModel {
                id: ModelId::new("regional-west-v1"),
                remote_model: "stream-v1".to_owned(),
                region: Some("west".to_owned()),
                legacy_secret_key: Some("regional.west.api_key".to_owned()),
            },
        ],
        endpoint: None,
        regions: vec![
            CloudAsrRegion {
                id: "east".to_owned(),
                name: "East".to_owned(),
                localized_names: vec![
                    ("en".to_owned(), "East".to_owned()),
                    ("zh-CN".to_owned(), "东部".to_owned()),
                ],
                endpoint: "wss://east.example.invalid/ws".to_owned(),
                secret_key: Some("cloud_asr.provider-regional.east.api_key".to_owned()),
            },
            CloudAsrRegion {
                id: "west".to_owned(),
                name: "West".to_owned(),
                localized_names: vec![("en".to_owned(), "West".to_owned())],
                endpoint: "wss://west.example.invalid/ws".to_owned(),
                secret_key: None,
            },
        ],
        preset_models: vec!["stream-v1".to_owned()],
        engine_settings: vec![
            ("audioFormat".to_owned(), "pcm_s16le".to_owned()),
            ("sampleRateHz".to_owned(), "16000".to_owned()),
            ("languageMixing".to_owned(), "mixed".to_owned()),
        ],
        supported_platforms: vec![PlatformTarget::MacosArm64],
        supported_languages: vec![lang("en")],
    }
}

#[test]
fn asr_engine_kind_lists_exactly_the_three_engines() {
    assert_eq!(
        AsrEngineKind::ALL,
        [
            AsrEngineKind::System,
            AsrEngineKind::Local,
            AsrEngineKind::Cloud
        ]
    );
    for kind in AsrEngineKind::ALL {
        assert_eq!(AsrEngineKind::from_str(kind.as_str()).unwrap(), kind);
        assert_eq!(kind.to_string(), kind.as_str());
    }
    assert_eq!(
        "unknown".parse::<AsrEngineKind>().unwrap_err().kind,
        ErrorKind::Validation
    );
}

#[test]
fn provider_builds_model_descriptor_for_preset_custom_model_region_and_endpoint_override() {
    let single = sample_provider();
    assert!(single.validate().is_ok());

    let built = single.to_model_descriptor("custom-v3", None, None).unwrap();
    assert_eq!(built.kind, ModelKind::Asr);
    assert!(built.runs_in_cloud);
    assert!(!built.provided_by_system);
    assert!(built.files.is_empty());
    assert_eq!(built.engine, ProviderId::new("provider-a"));
    assert_eq!(built.engine_setting("protocol"), Some("token-stream-ws"));
    assert_eq!(
        built.engine_setting("endpoint"),
        Some("wss://speech.example.invalid/ws")
    );
    assert_eq!(
        built.engine_setting("secretKey"),
        Some("cloud_asr.provider-a.api_key")
    );
    assert_eq!(built.engine_setting("remoteModel"), Some("custom-v3"));
    assert_eq!(built.engine_setting("audioFormat"), Some("pcm_s16le"));

    let overridden = single
        .to_model_descriptor("v2-rt", None, Some("wss://proxy.example.invalid/ws"))
        .unwrap();
    assert_eq!(
        overridden.engine_setting("endpoint"),
        Some("wss://proxy.example.invalid/ws")
    );

    let regional = multi_region_provider();
    assert!(regional.validate().is_ok());
    assert_eq!(
        regional
            .to_model_descriptor("stream-v1", None, None)
            .unwrap_err()
            .kind,
        ErrorKind::Validation
    );

    let east = regional
        .to_model_descriptor("stream-v1", Some("east"), None)
        .unwrap();
    assert_eq!(
        east.engine_setting("endpoint"),
        Some("wss://east.example.invalid/ws")
    );
    assert_eq!(
        east.engine_setting("secretKey"),
        Some("cloud_asr.provider-regional.east.api_key")
    );

    let west = regional
        .to_model_descriptor("stream-v1", Some("west"), None)
        .unwrap();
    assert_eq!(
        west.engine_setting("secretKey"),
        Some("cloud_asr.provider-regional.api_key")
    );
    assert_ne!(
        east.id, west.id,
        "distinct regions of the same provider and remote model must have distinct model IDs"
    );

    let custom_over_region = regional
        .to_model_descriptor("stream-v1", Some("east"), Some("wss://custom.invalid/ws"))
        .unwrap();
    assert_eq!(
        custom_over_region.engine_setting("endpoint"),
        Some("wss://custom.invalid/ws")
    );
    assert_eq!(
        custom_over_region.engine_setting("secretKey"),
        Some("cloud_asr.provider-regional.api_key")
    );
    assert_ne!(custom_over_region.id, east.id);
    assert_ne!(custom_over_region.id, west.id);
    let custom_default = single.to_model_descriptor("v2-rt", None, None).unwrap();
    assert_ne!(
        overridden.id, custom_default.id,
        "custom endpoint override must not collide with the provider's default endpoint"
    );
    let overridden_again = single
        .to_model_descriptor("v2-rt", None, Some("wss://proxy.example.invalid/ws"))
        .unwrap();
    assert_eq!(overridden.id, overridden_again.id);
}

#[test]
fn invalid_provider_definitions_are_rejected() {
    let mut no_endpoint = sample_provider();
    no_endpoint.endpoint = None;
    assert_eq!(
        no_endpoint.validate().unwrap_err().kind,
        ErrorKind::Validation
    );

    for bad_url in [
        "https://speech.example.invalid/ws",
        "wss://user:pass@speech.example.invalid/ws",
        "wss://speech.example.invalid/ws with space",
    ] {
        let mut p = sample_provider();
        p.endpoint = Some(bad_url.to_owned());
        assert_eq!(
            p.validate().unwrap_err().kind,
            ErrorKind::Validation,
            "{bad_url}"
        );
    }

    for reserved in ["protocol", "endpoint", "secretKey", "remoteModel"] {
        let mut p = sample_provider();
        p.engine_settings
            .push((reserved.to_owned(), "dup".to_owned()));
        assert_eq!(
            p.validate().unwrap_err().kind,
            ErrorKind::Validation,
            "{reserved}"
        );
    }

    let mut bad_region = multi_region_provider();
    bad_region.legacy_models[0].region = Some("north".to_owned());
    assert_eq!(
        bad_region.validate().unwrap_err().kind,
        ErrorKind::Validation
    );

    let mut bad_legacy_key = sample_provider();
    bad_legacy_key.legacy_models[0].legacy_secret_key = Some("undeclared.key".to_owned());
    assert_eq!(
        bad_legacy_key.validate().unwrap_err().kind,
        ErrorKind::Validation
    );

    let mut same_key = sample_provider();
    same_key.legacy_secret_keys = vec![same_key.secret_key.clone()];
    assert_eq!(same_key.validate().unwrap_err().kind, ErrorKind::Validation);

    let single = sample_provider();
    assert_eq!(
        single
            .to_model_descriptor("   ", None, None)
            .unwrap_err()
            .kind,
        ErrorKind::Validation
    );
}
