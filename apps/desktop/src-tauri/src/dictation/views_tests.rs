use std::str::FromStr;

use dictation_types::{
    Language, Languages, ModeId, ModelDescriptor, ModelFile, ModelId, ModelKind, PlatformTarget,
    ProviderId, Transcript, TranscriptId,
};
use runtime::{LlmUnavailableKind, ModeNotReadyReason};
use serde_json::json;

use super::*;

#[path = "views_tests/history.rs"]
mod history;

fn language(code: &str) -> Language {
    Language::from_str(code).expect("valid language tag")
}

#[test]
fn partial_event_serializes_with_expected_kind_and_fields() {
    let event = RuntimeEvent::Dictation(PipelineEvent::Partial {
        id: TranscriptId::new("dictation-1"),
        stable: "We meet".to_owned(),
        pending: " at noon".to_owned(),
    });
    let value = serde_json::to_value(DictationView::from(&event)).unwrap();
    assert_eq!(
        value,
        json!({
            "kind": "partial",
            "id": "dictation-1",
            "stable": "We meet",
            "pending": " at noon",
        })
    );
}

#[test]
fn partial_event_keeps_empty_pending_field() {
    let event = RuntimeEvent::Dictation(PipelineEvent::Partial {
        id: TranscriptId::new("dictation-2"),
        stable: "We meet at noon.".to_owned(),
        pending: String::new(),
    });
    let value = serde_json::to_value(DictationView::from(&event)).unwrap();
    assert_eq!(
        value,
        json!({
            "kind": "partial",
            "id": "dictation-2",
            "stable": "We meet at noon.",
            "pending": "",
        })
    );
}

#[test]
fn model_view_serializes_engine_and_local_runtime_fields() {
    let status = ModelStatus {
        descriptor: ModelDescriptor {
            id: ModelId::new("local-a"),
            name: "Local A".to_owned(),
            kind: ModelKind::Asr,
            engine: ProviderId::new("local-engine"),
            group: Some("fast".to_owned()),
            license: None,
            capabilities: Vec::new(),
            recommended_for: Vec::new(),
            files: vec![ModelFile {
                path: "weights.bin".to_owned(),
                size_bytes: 2,
                sha256: String::new(),
                download_urls: Vec::new(),
                unpack: None,
            }],
            provided_by_system: false,
            runs_in_cloud: false,
            named_paths: Vec::new(),
            engine_settings: vec![
                ("sampleRateHz".to_owned(), "16000".to_owned()),
                ("languageMixing".to_owned(), "mixed".to_owned()),
                ("supportsHotwords".to_owned(), "true".to_owned()),
            ],
            supported_platforms: vec![PlatformTarget::MacosArm64],
            supported_languages: vec![language("pt"), language("ko")],
        },
        state: ModelInstallState::Downloading {
            downloaded_bytes: 1,
            total_bytes: 2,
        },
    };

    let serialized = serde_json::to_value(ModelView::from(&status)).expect("valid JSON");
    assert_eq!(
        serialized,
        json!({
            "id": "local-a",
            "name": "Local A",
            "engine": "local-engine",
            "providedBySystem": false,
            "runsInCloud": false,
            "secretKey": null,
            "group": "fast",
            "sizeBytes": 2,
            "files": ["weights.bin"],
            "languages": ["pt", "ko"],
            "localeMap": null,
            "languageMixing": { "kind": "mixed", "maxLanguages": null },
            "supportsHotwords": true,
            "state": "downloading",
            "downloadedBytes": 1,
        })
    );

    let paused = ModelStatus {
        state: ModelInstallState::Paused {
            downloaded_bytes: 1,
            total_bytes: 2,
        },
        ..status
    };
    let paused_json = serde_json::to_value(ModelView::from(&paused)).expect("valid JSON");
    assert_eq!(paused_json["state"], json!("paused"));
    assert_eq!(paused_json["downloadedBytes"], json!(1));
}

#[test]
fn model_view_serializes_system_provided_model_and_capabilities() {
    let status = ModelStatus {
        descriptor: ModelDescriptor {
            id: ModelId::new("system-a"),
            name: "System A".to_owned(),
            kind: ModelKind::Asr,
            engine: ProviderId::new("system-engine"),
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
                ("supportsHotwords".to_owned(), "false".to_owned()),
                ("locale.ja-JP".to_owned(), "ja_JP".to_owned()),
            ],
            supported_platforms: vec![PlatformTarget::MacosArm64],
            supported_languages: vec![language("ja")],
        },
        state: ModelInstallState::Installed {
            local_path: String::new(),
            loaded_in_memory: false,
        },
    };

    let serialized = serde_json::to_value(ModelView::from(&status)).expect("valid JSON");
    assert_eq!(
        serialized,
        json!({
            "id": "system-a",
            "name": "System A",
            "engine": "system-engine",
            "providedBySystem": true,
            "runsInCloud": false,
            "secretKey": null,
            "group": null,
            "sizeBytes": 0,
            "files": [],
            "languages": ["ja"],
            "localeMap": { "ja-JP": "ja_JP" },
            "languageMixing": { "kind": "one" },
            "supportsHotwords": false,
            "state": "installed",
            "downloadedBytes": 0,
        })
    );

    let first_only = ModelStatus {
        descriptor: ModelDescriptor {
            engine_settings: vec![
                ("sampleRateHz".to_owned(), "16000".to_owned()),
                ("languageMixing".to_owned(), "first-only".to_owned()),
                ("supportsHotwords".to_owned(), "false".to_owned()),
                ("locale.ja-JP".to_owned(), "ja_JP".to_owned()),
            ],
            ..status.descriptor.clone()
        },
        state: status.state.clone(),
    };
    let first_only_json = serde_json::to_value(ModelView::from(&first_only)).expect("valid JSON");
    assert_eq!(
        first_only_json["languageMixing"],
        json!({ "kind": "firstOnly" })
    );

    let bounded = ModelStatus {
        descriptor: ModelDescriptor {
            engine_settings: vec![
                ("sampleRateHz".to_owned(), "16000".to_owned()),
                ("languageMixing".to_owned(), "mixed".to_owned()),
                ("maxMixedLanguages".to_owned(), "2".to_owned()),
            ],
            ..status.descriptor.clone()
        },
        state: status.state.clone(),
    };
    let bounded_json = serde_json::to_value(ModelView::from(&bounded)).expect("valid JSON");
    assert_eq!(
        bounded_json["languageMixing"],
        json!({ "kind": "mixed", "maxLanguages": 2 })
    );

    let incomplete = ModelStatus {
        descriptor: ModelDescriptor {
            engine_settings: Vec::new(),
            ..status.descriptor
        },
        state: status.state,
    };
    let incomplete_json = serde_json::to_value(ModelView::from(&incomplete)).expect("valid JSON");
    assert_eq!(incomplete_json["languageMixing"], json!(null));
    assert_eq!(incomplete_json["supportsHotwords"], json!(false));
}

#[test]
fn model_view_serializes_cloud_model_capabilities_secret_key_and_needs_secret_state() {
    let status = ModelStatus {
        descriptor: ModelDescriptor {
            id: ModelId::new("cloud-a"),
            name: "Cloud A".to_owned(),
            kind: ModelKind::Asr,
            engine: ProviderId::new("cloud-engine"),
            group: None,
            license: None,
            capabilities: Vec::new(),
            recommended_for: Vec::new(),
            files: Vec::new(),
            provided_by_system: false,
            runs_in_cloud: true,
            named_paths: Vec::new(),
            engine_settings: vec![
                ("protocol".to_owned(), "token-stream-ws".to_owned()),
                ("endpoint".to_owned(), "wss://example.invalid/ws".to_owned()),
                ("secretKey".to_owned(), "cloud.api_key".to_owned()),
                ("remoteModel".to_owned(), "remote-v1".to_owned()),
                ("audioFormat".to_owned(), "pcm_s16le".to_owned()),
                ("sampleRateHz".to_owned(), "16000".to_owned()),
                ("languageMixing".to_owned(), "mixed".to_owned()),
                ("supportsHotwords".to_owned(), "true".to_owned()),
            ],
            supported_platforms: vec![PlatformTarget::MacosArm64],
            supported_languages: vec![language("ja"), language("en")],
        },
        state: ModelInstallState::NeedsSecret,
    };

    let serialized = serde_json::to_value(ModelView::from(&status)).expect("valid JSON");
    assert_eq!(
        serialized,
        json!({
            "id": "cloud-a",
            "name": "Cloud A",
            "engine": "cloud-engine",
            "providedBySystem": false,
            "runsInCloud": true,
            "secretKey": "cloud.api_key",
            "group": null,
            "sizeBytes": 0,
            "files": [],
            "languages": ["ja", "en"],
            "localeMap": null,
            "languageMixing": { "kind": "mixed", "maxLanguages": null },
            "supportsHotwords": true,
            "state": "needsSecret",
            "downloadedBytes": 0,
        })
    );
}

#[test]
fn permission_views_serialize_every_kind_and_status() {
    use PermissionKind as K;
    use PermissionStatus as S;
    let report = PermissionReport::new(vec![
        (K::Microphone, S::Granted),
        (K::Accessibility, S::Denied),
        (K::InputMonitoring, S::NotDetermined),
        (K::SystemAudio, S::Restricted),
        (K::PortalGlobalShortcuts, S::Denied),
        (K::PortalRemoteInput, S::NotDetermined),
    ]);
    assert_eq!(
        serde_json::to_value(permission_views(&report)).expect("valid JSON"),
        json!([
            { "kind": "microphone", "status": "granted" },
            { "kind": "accessibility", "status": "denied" },
            { "kind": "inputMonitoring", "status": "notDetermined" },
            { "kind": "systemAudio", "status": "restricted" },
            { "kind": "portalGlobalShortcuts", "status": "denied" },
            { "kind": "portalRemoteInput", "status": "notDetermined" },
        ])
    );
    assert_eq!(
        serde_json::to_value(permission_views(&PermissionReport::default())).expect("valid JSON"),
        json!([])
    );
}

#[test]
fn mode_not_ready_events_serialize_every_reason() {
    for (reason, expected) in [
        (
            ModeNotReadyReason::TargetLanguageMissing,
            "targetLanguageMissing",
        ),
        (ModeNotReadyReason::LlmModelMissing, "llmModelMissing"),
        (
            ModeNotReadyReason::LlmModelUnavailable,
            "llmModelUnavailable",
        ),
    ] {
        let event = RuntimeEvent::ModeNotReady {
            mode: ModeId::new("translate"),
            reason,
            unavailable: None,
            detail: None,
        };
        assert_eq!(
            serde_json::to_value(DictationView::from(&event)).expect("valid JSON"),
            json!({
                "kind": "modeNotReady",
                "mode": "translate",
                "reason": expected,
            })
        );
    }

    let with_cause = RuntimeEvent::ModeNotReady {
        mode: ModeId::new("translate"),
        reason: ModeNotReadyReason::LlmModelUnavailable,
        unavailable: Some(LlmUnavailableKind::HelperMissing),
        detail: Some("helper binary missing on disk".to_owned()),
    };
    assert_eq!(
        serde_json::to_value(DictationView::from(&with_cause)).expect("valid JSON"),
        json!({
            "kind": "modeNotReady",
            "mode": "translate",
            "reason": "llmModelUnavailable",
            "unavailableReason": "helperMissing",
        })
    );
}

#[test]
fn completed_copied_event_carries_active_paste_shortcut() {
    let view_for = |id: &str, insert: dictation_types::InsertOutcome| {
        let outcome = pipeline::DictationOutcome {
            transcript: Transcript::new(
                TranscriptId::new(id),
                "hello",
                Languages::parse("en").unwrap(),
            )
            .with_final_text("Hello."),
            insert: Some(insert),
            mode_id: None,
            corrected: false,
            pre_correction_text: None,
            mode_applied: false,
            truncated: false,
            recorded_audio: None,
        };
        serde_json::to_value(DictationView::from_runtime_event(
            &RuntimeEvent::Dictation(PipelineEvent::Completed {
                outcome: Box::new(outcome),
            }),
            Some(PasteShortcut::CtrlShiftV),
        ))
        .expect("valid JSON")
    };

    let copied_view = view_for(
        "t-copy",
        dictation_types::InsertOutcome::fallback_copied("no focus", None),
    );
    assert_eq!(copied_view["copied"], json!(true));
    assert_eq!(copied_view["pasteShortcut"], json!("ctrl-shift-v"));

    let inserted_view = view_for(
        "t-inserted",
        dictation_types::InsertOutcome::success(
            dictation_types::InsertMethod::PasteWithClipboardRestore,
        ),
    );
    assert_eq!(inserted_view["copied"], json!(false));
    assert_eq!(inserted_view["pasteShortcut"], json!(null));
}

#[test]
fn microphone_no_signal_events_serialize_active_flag_for_capsule_notice() {
    for active in [true, false] {
        let event = RuntimeEvent::Dictation(PipelineEvent::MicrophoneNoSignal {
            id: TranscriptId::new("dictation-1"),
            active,
        });
        assert_eq!(
            serde_json::to_value(DictationView::from(&event)).expect("valid JSON"),
            json!({
                "kind": "microphoneNoSignal",
                "active": active,
            })
        );
    }
}

#[test]
fn llm_processing_events_serialize_with_optional_mode() {
    let correction = RuntimeEvent::Dictation(PipelineEvent::LlmProcessing {
        id: TranscriptId::new("dictation-1"),
        mode: None,
    });
    assert_eq!(
        serde_json::to_value(DictationView::from(&correction)).expect("valid JSON"),
        json!({
            "kind": "llmProcessing",
            "mode": null,
        })
    );

    let translation = RuntimeEvent::Dictation(PipelineEvent::LlmProcessing {
        id: TranscriptId::new("dictation-2"),
        mode: Some(ModeId::new("translate")),
    });
    assert_eq!(
        serde_json::to_value(DictationView::from(&translation)).expect("valid JSON"),
        json!({
            "kind": "llmProcessing",
            "mode": "translate",
        })
    );
}
