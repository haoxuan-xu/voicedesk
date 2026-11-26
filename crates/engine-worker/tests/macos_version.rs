//! Verifies that `system-speech` worker loading and asset commands check the macOS minimum
//! version before spawning the helper binary, while cross-platform engines remain ungated.

use std::path::Path;
use std::sync::Arc;

use asr_local::{
    BackendSpec, ModelBackend, RecognitionTuning, SherpaOnnxSpec, SystemSpeechAssetTuning,
    SystemSpeechSpec,
};
use dictation_types::{
    CancelToken, ErrorKind, Language, ModelDescriptor, ModelId, ModelKind, PlatformTarget,
    ProviderId,
};
use engine_worker::{
    OsVersion, WorkerBackend, WorkerCommand, current_macos_version,
    install_system_speech_asset_for_macos_version, macos_version_below_minimum,
    minimum_system_helper_macos_version, parse_minimum_macos_version_json,
    query_system_speech_assets_for_macos_version, release_system_speech_asset_for_macos_version,
};

fn system_speech_model() -> ModelDescriptor {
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
            ("locale.en".to_owned(), "en_US".to_owned()),
        ],
        supported_platforms: vec![PlatformTarget::MacosArm64, PlatformTarget::MacosX64],
        supported_languages: vec![Language::parse("en").unwrap()],
    }
}

fn sherpa_onnx_model() -> ModelDescriptor {
    ModelDescriptor {
        id: ModelId::new("test-sherpa-onnx"),
        name: "Cross-platform ASR".to_owned(),
        kind: ModelKind::Asr,
        engine: SherpaOnnxSpec::new().engine_id(),
        group: None,
        license: None,
        capabilities: Vec::new(),
        recommended_for: Vec::new(),
        files: Vec::new(),
        provided_by_system: false,
        runs_in_cloud: false,
        named_paths: Vec::new(),
        engine_settings: vec![
            ("sampleRateHz".to_owned(), "16000".to_owned()),
            ("languageMixing".to_owned(), "one".to_owned()),
        ],
        supported_platforms: PlatformTarget::ALL.to_vec(),
        supported_languages: vec![Language::parse("en").unwrap()],
    }
}

#[test]
fn minimum_version_matches_single_source_helpers_config_and_gates_boundaries() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../helpers/system-helpers.json");
    let raw = std::fs::read_to_string(&path).expect("helpers/system-helpers.json must exist");
    let parsed = parse_minimum_macos_version_json(&raw).expect("valid system-helpers.json");
    let min = minimum_system_helper_macos_version();
    assert_eq!(min, parsed);

    assert_eq!(macos_version_below_minimum(None, min), None);
    assert_eq!(
        macos_version_below_minimum(Some(OsVersion::new(13, 3, 0)), min),
        Some(OsVersion::new(13, 3, 0))
    );
    assert_eq!(
        macos_version_below_minimum(Some(OsVersion::new(25, 9, 9)), min),
        Some(OsVersion::new(25, 9, 9))
    );
    assert_eq!(macos_version_below_minimum(Some(min), min), None);

    if cfg!(target_os = "macos") {
        assert!(current_macos_version().is_some());
    } else {
        assert_eq!(current_macos_version(), None);
    }
}

#[test]
fn system_speech_load_and_asset_commands_block_old_macos_before_spawning() {
    let nonexistent = WorkerCommand::new("/nonexistent/voicedeck-system-speech");
    let model = system_speech_model();
    let macos_tuning = RecognitionTuning::bundled_for_platform("macos").unwrap();
    let asset_tuning = SystemSpeechAssetTuning {
        query_timeout_ms: 1_000,
        install_timeout_ms: 1_000,
        release_timeout_ms: 1_000,
        progress_poll_ms: 100,
        zero_progress_indeterminate_ms: 2_000,
        cancel_grace_ms: 200,
    };

    for old in [
        OsVersion::new(13, 3, 0),
        OsVersion::new(15, 5, 0),
        OsVersion::new(25, 9, 9),
    ] {
        let backend = WorkerBackend::new(Arc::new(SystemSpeechSpec::new()), nonexistent.clone())
            .with_host_macos_version(Some(old));
        let load_err = backend
            .load(&model, Path::new(""), &macos_tuning, &CancelToken::new())
            .err()
            .expect("load must fail on old macOS");
        assert_eq!(
            load_err.kind,
            ErrorKind::SystemSpeechUnsupportedOsVersion,
            "old={old}: {load_err}"
        );

        let query_err = query_system_speech_assets_for_macos_version(
            &nonexistent,
            &["en_US".to_owned()],
            1_000,
            &asset_tuning,
            Some(old),
        )
        .unwrap_err();
        assert_eq!(
            query_err.kind,
            ErrorKind::SystemSpeechUnsupportedOsVersion,
            "old={old}: {query_err}"
        );

        let install_err = install_system_speech_asset_for_macos_version(
            &nonexistent,
            "en_US",
            1_000,
            &asset_tuning,
            &|_| {},
            &CancelToken::new(),
            Some(old),
        )
        .unwrap_err();
        assert_eq!(
            install_err.kind,
            ErrorKind::SystemSpeechUnsupportedOsVersion,
            "old={old}: {install_err}"
        );

        let release_err = release_system_speech_asset_for_macos_version(
            &nonexistent,
            "en_US",
            1_000,
            &asset_tuning,
            Some(old),
        )
        .unwrap_err();
        assert_eq!(
            release_err.kind,
            ErrorKind::SystemSpeechUnsupportedOsVersion,
            "old={old}: {release_err}"
        );
    }

    let min = minimum_system_helper_macos_version();
    for allowed in [Some(min), None] {
        let backend = WorkerBackend::new(Arc::new(SystemSpeechSpec::new()), nonexistent.clone())
            .with_host_macos_version(allowed);
        let load_err = backend
            .load(&model, Path::new(""), &macos_tuning, &CancelToken::new())
            .err()
            .expect("nonexistent helper should fail to spawn");
        assert_eq!(
            load_err.kind,
            ErrorKind::AsrEngine,
            "allowed={allowed:?}: {load_err}"
        );
        assert!(
            load_err.message.contains("could not be started"),
            "allowed={allowed:?}: {load_err}"
        );

        let query_err = query_system_speech_assets_for_macos_version(
            &nonexistent,
            &["en_US".to_owned()],
            1_000,
            &asset_tuning,
            allowed,
        )
        .unwrap_err();
        assert_eq!(
            query_err.kind,
            ErrorKind::AsrEngine,
            "allowed={allowed:?}: {query_err}"
        );
        assert!(
            query_err.message.contains("could not be started"),
            "allowed={allowed:?}: {query_err}"
        );
    }

    let host_tuning = RecognitionTuning::bundled().unwrap();
    let sherpa_model = sherpa_onnx_model();
    let sherpa_spec: Arc<dyn BackendSpec> = Arc::new(SherpaOnnxSpec::new());
    let sherpa_backend = WorkerBackend::new(sherpa_spec, nonexistent)
        .with_host_macos_version(Some(OsVersion::new(13, 3, 0)));
    let sherpa_err = sherpa_backend
        .load(
            &sherpa_model,
            Path::new(""),
            &host_tuning,
            &CancelToken::new(),
        )
        .err()
        .expect("nonexistent sherpa worker should fail to spawn");
    assert_eq!(sherpa_err.kind, ErrorKind::AsrEngine);
    assert!(sherpa_err.message.contains("could not be started"));
}

#[cfg(not(target_os = "macos"))]
#[test]
fn system_speech_load_rejects_host_bundled_tuning_without_macos_provider() {
    let backend = WorkerBackend::new(
        Arc::new(SystemSpeechSpec::new()),
        WorkerCommand::new("/nonexistent/voicedeck-system-speech"),
    );
    let model = system_speech_model();
    let host_tuning = RecognitionTuning::bundled().unwrap();
    let err = backend
        .load(&model, Path::new(""), &host_tuning, &CancelToken::new())
        .err()
        .expect("host bundled tuning off macOS has no system-speech execution provider");
    assert_eq!(err.kind, ErrorKind::Validation, "{err}");
    assert!(err.message.contains("system-speech"), "{err}");
}
