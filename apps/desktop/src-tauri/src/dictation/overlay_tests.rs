use dictation_types::{
    AppError, InputLevel, InsertMethod, InsertOutcome, Languages, ModeId, ModelId, PermissionKind,
    Transcript, TranscriptId,
};
use pipeline::{DictationOutcome, DictationState, PipelineEvent};
use runtime::{ModeNotReadyReason, RuntimeEvent};

use super::super::views::DictationView;
use super::{CapsuleAction, CapsuleTracker, capsule_action};

fn inserted_outcome(mode_id: Option<ModeId>, text: &str) -> DictationOutcome {
    DictationOutcome {
        transcript: Transcript::new(
            TranscriptId::new("t-1"),
            text,
            Languages::parse("en").unwrap(),
        ),
        insert: Some(InsertOutcome::success(
            InsertMethod::PasteWithClipboardRestore,
        )),
        mode_id,
        corrected: false,
        pre_correction_text: None,
        mode_applied: false,
        truncated: false,
        recorded_audio: None,
    }
}

#[test]
fn capsule_action_routes_every_runtime_event_accurately() {
    assert_eq!(
        capsule_action(&RuntimeEvent::Listening(InputLevel::new())),
        CapsuleAction::ShowWithLevel
    );
    assert_eq!(
        capsule_action(&RuntimeEvent::Dictation(PipelineEvent::StateChanged {
            id: TranscriptId::new("t-1"),
            from: DictationState::Recording,
            to: DictationState::Processing,
        })),
        CapsuleAction::StopLevel
    );
    assert_eq!(
        capsule_action(&RuntimeEvent::Dictation(PipelineEvent::StateChanged {
            id: TranscriptId::new("t-1"),
            from: DictationState::Idle,
            to: DictationState::Recording,
        })),
        CapsuleAction::None
    );
    assert_eq!(
        capsule_action(&RuntimeEvent::Dictation(
            PipelineEvent::MicrophoneNoSignal {
                id: TranscriptId::new("t-1"),
                active: true,
            }
        )),
        CapsuleAction::None
    );
    assert_eq!(
        capsule_action(&RuntimeEvent::Dictation(
            PipelineEvent::MicrophoneNoSignal {
                id: TranscriptId::new("t-1"),
                active: false,
            }
        )),
        CapsuleAction::None
    );
    assert_eq!(
        capsule_action(&RuntimeEvent::Dictation(PipelineEvent::LlmProcessing {
            id: TranscriptId::new("t-1"),
            mode: None,
        })),
        CapsuleAction::None
    );

    assert_eq!(
        capsule_action(&RuntimeEvent::Dictation(PipelineEvent::Completed {
            outcome: Box::new(inserted_outcome(None, "hello")),
        })),
        CapsuleAction::Hide
    );

    let copied_fallback = DictationOutcome {
        transcript: Transcript::new(
            TranscriptId::new("t-1"),
            "hello",
            Languages::parse("en").unwrap(),
        ),
        insert: Some(InsertOutcome::fallback_copied("not read", None)),
        mode_id: None,
        corrected: false,
        pre_correction_text: None,
        mode_applied: false,
        truncated: false,
        recorded_audio: None,
    };
    assert_eq!(
        capsule_action(&RuntimeEvent::Dictation(PipelineEvent::Completed {
            outcome: Box::new(copied_fallback),
        })),
        CapsuleAction::None
    );

    assert_eq!(
        capsule_action(&RuntimeEvent::Dictation(PipelineEvent::ModeInputReady {
            id: TranscriptId::new("t-ask"),
            mode: ModeId::new("ask"),
            text: "Question?".to_owned(),
        })),
        CapsuleAction::Hide
    );
    assert_eq!(
        capsule_action(&RuntimeEvent::Dictation(PipelineEvent::Failed {
            id: TranscriptId::new("t-ask"),
            error: AppError::network("offline"),
            mode_id: Some(ModeId::new("ask")),
            text: Some("Question?".to_owned()),
            transcript: None,
            recorded_audio: None,
        })),
        CapsuleAction::Hide
    );
    assert_eq!(
        capsule_action(&RuntimeEvent::Dictation(PipelineEvent::Cancelled {
            id: TranscriptId::new("t-1"),
        })),
        CapsuleAction::Hide
    );
    assert_eq!(
        capsule_action(&RuntimeEvent::ModelMissing),
        CapsuleAction::ShowError
    );
    assert_eq!(
        capsule_action(&RuntimeEvent::ModeNotReady {
            mode: ModeId::new("translate"),
            reason: ModeNotReadyReason::TargetLanguageMissing,
            unavailable: None,
            detail: None,
        }),
        CapsuleAction::ShowError
    );
    assert_eq!(
        capsule_action(&RuntimeEvent::ModelLoaded(ModelId::new("m-1"))),
        CapsuleAction::None
    );
    assert_eq!(
        capsule_action(&RuntimeEvent::ShortcutsStopped),
        CapsuleAction::None
    );
    assert_eq!(
        capsule_action(&RuntimeEvent::DismissRequested),
        CapsuleAction::None
    );
    assert_eq!(
        capsule_action(&RuntimeEvent::Failed(AppError::internal("err"))),
        CapsuleAction::None
    );
}

#[test]
fn capsule_action_shows_error_for_every_shortcut_start_failure() {
    let mode_and_model_failures = [
        RuntimeEvent::ModelMissing,
        RuntimeEvent::ModeNotReady {
            mode: ModeId::new("translate"),
            reason: ModeNotReadyReason::TargetLanguageMissing,
            unavailable: None,
            detail: None,
        },
        RuntimeEvent::ModeNotReady {
            mode: ModeId::new("translate"),
            reason: ModeNotReadyReason::LlmModelMissing,
            unavailable: None,
            detail: None,
        },
        RuntimeEvent::ModeNotReady {
            mode: ModeId::new("translate"),
            reason: ModeNotReadyReason::LlmModelUnavailable,
            unavailable: None,
            detail: None,
        },
        RuntimeEvent::ModeNotReady {
            mode: ModeId::new("ask"),
            reason: ModeNotReadyReason::LlmModelMissing,
            unavailable: None,
            detail: None,
        },
        RuntimeEvent::ModeNotReady {
            mode: ModeId::new("ask"),
            reason: ModeNotReadyReason::LlmModelUnavailable,
            unavailable: None,
            detail: None,
        },
    ];
    for event in &mode_and_model_failures {
        assert_eq!(
            capsule_action(event),
            CapsuleAction::ShowError,
            "expected ShowError for {event:?}"
        );
    }

    let model_unavailable_failures = [
        (AppError::model("corrupted model"), "modelStore"),
        (AppError::unsupported("missing engine"), "unsupported"),
        (AppError::not_found("model not in catalog"), "notFound"),
    ];
    for (error, expected_reason) in model_unavailable_failures {
        let event = RuntimeEvent::ModelUnavailable(error);
        assert_eq!(
            capsule_action(&event),
            CapsuleAction::ShowError,
            "expected ShowError for {event:?}"
        );
        assert_eq!(
            serde_json::to_value(DictationView::from(&event)).unwrap(),
            serde_json::json!({
                "kind": "modelUnavailable",
                "problem": {
                    "reason": expected_reason,
                    "permission": null,
                },
            })
        );
    }

    let start_failures = [
        (
            AppError::unsupported_language("unsupported lang"),
            "unsupportedLanguage",
            None,
        ),
        (
            AppError::unsupported_language_combination("single language only"),
            "unsupportedLanguageCombination",
            None,
        ),
        (
            AppError::unsupported_language_variants("conflicting variants"),
            "unsupportedLanguageVariants",
            None,
        ),
        (AppError::asr("engine failed to start"), "asrEngine", None),
        (
            AppError::audio("microphone could not open"),
            "audioDevice",
            None,
        ),
        (
            AppError::permission_denied(Some(PermissionKind::Microphone), "microphone denied"),
            "permissionDenied",
            Some("microphone"),
        ),
        (
            AppError::permission_denied(Some(PermissionKind::SystemAudio), "system audio denied"),
            "permissionDenied",
            Some("systemAudio"),
        ),
        (
            AppError::secret_missing("missing api key"),
            "secretMissing",
            None,
        ),
        (
            AppError::system_speech_asset_missing("asset missing"),
            "systemSpeechAssetMissing",
            None,
        ),
        (
            AppError::system_speech_quota_full("quota full"),
            "systemSpeechQuotaFull",
            None,
        ),
        (
            AppError::system_speech_unsupported_os_version("old os"),
            "systemSpeechUnsupportedOsVersion",
            None,
        ),
        (AppError::validation("missing setting"), "validation", None),
        (AppError::not_found("mode missing"), "notFound", None),
        (
            AppError::unsupported("unsupported source"),
            "unsupported",
            None,
        ),
    ];
    for (error, expected_reason, expected_permission) in start_failures {
        let event = RuntimeEvent::StartFailed(error);
        assert_eq!(
            capsule_action(&event),
            CapsuleAction::ShowError,
            "expected ShowError for {event:?}"
        );
        assert_eq!(
            serde_json::to_value(DictationView::from(&event)).unwrap(),
            serde_json::json!({
                "kind": "error",
                "problem": {
                    "reason": expected_reason,
                    "permission": expected_permission,
                },
                "fromShortcut": true,
            })
        );
    }
}

fn failed_event(id: &str, error: AppError, mode: Option<&str>, text: Option<&str>) -> RuntimeEvent {
    RuntimeEvent::Dictation(PipelineEvent::Failed {
        id: TranscriptId::new(id),
        error,
        mode_id: mode.map(ModeId::new),
        text: text.map(str::to_owned),
        transcript: None,
        recorded_audio: None,
    })
}

#[test]
fn capsule_action_shows_error_for_mid_recording_and_processing_failures() {
    let mid_run_failures = [
        RuntimeEvent::Dictation(PipelineEvent::RecordingEnded {
            id: TranscriptId::new("t-1"),
            reason: AppError::audio("microphone disconnected"),
        }),
        failed_event("t-1", AppError::asr("recognition crashed"), None, None),
        failed_event(
            "t-2",
            AppError::network("offline"),
            Some("translate"),
            Some("hello"),
        ),
        failed_event(
            "t-1",
            AppError::audio("no audio captured"),
            Some("ask"),
            None,
        ),
        failed_event(
            "t-1",
            AppError::asr("empty question"),
            Some("ask"),
            Some("   "),
        ),
    ];
    for event in &mid_run_failures {
        assert_eq!(
            capsule_action(event),
            CapsuleAction::ShowError,
            "expected ShowError for {event:?}"
        );
    }
}

#[test]
fn capsule_tracker_keeps_capsule_visible_after_recording_ended_completes() {
    let mut tracker = CapsuleTracker::default();

    assert_eq!(
        tracker.action(&RuntimeEvent::Listening(InputLevel::new())),
        CapsuleAction::ShowWithLevel
    );
    assert_eq!(
        tracker.action(&RuntimeEvent::Dictation(PipelineEvent::RecordingEnded {
            id: TranscriptId::new("t-1"),
            reason: AppError::audio("microphone unplugged"),
        })),
        CapsuleAction::ShowError
    );
    assert_eq!(
        tracker.action(&RuntimeEvent::Dictation(PipelineEvent::StateChanged {
            id: TranscriptId::new("t-1"),
            from: DictationState::Recording,
            to: DictationState::Processing,
        })),
        CapsuleAction::StopLevel
    );
    assert_eq!(
        tracker.action(&RuntimeEvent::Dictation(PipelineEvent::Completed {
            outcome: Box::new(inserted_outcome(None, "partial speech")),
        })),
        CapsuleAction::ShowError
    );

    assert_eq!(
        tracker.action(&RuntimeEvent::Listening(InputLevel::new())),
        CapsuleAction::ShowWithLevel
    );
    assert_eq!(
        tracker.action(&RuntimeEvent::Dictation(PipelineEvent::StateChanged {
            id: TranscriptId::new("t-2"),
            from: DictationState::Recording,
            to: DictationState::Processing,
        })),
        CapsuleAction::StopLevel
    );
    assert_eq!(
        tracker.action(&RuntimeEvent::Dictation(PipelineEvent::Completed {
            outcome: Box::new(inserted_outcome(None, "normal speech")),
        })),
        CapsuleAction::Hide
    );

    assert_eq!(
        tracker.action(&RuntimeEvent::Listening(InputLevel::new())),
        CapsuleAction::ShowWithLevel
    );
    assert_eq!(
        tracker.action(&RuntimeEvent::Dictation(PipelineEvent::RecordingEnded {
            id: TranscriptId::new("t-3"),
            reason: AppError::audio("microphone unplugged"),
        })),
        CapsuleAction::ShowError
    );
    assert_eq!(
        tracker.action(&RuntimeEvent::Dictation(PipelineEvent::Cancelled {
            id: TranscriptId::new("t-3"),
        })),
        CapsuleAction::Hide
    );

    assert_eq!(
        tracker.action(&RuntimeEvent::Listening(InputLevel::new())),
        CapsuleAction::ShowWithLevel
    );
    assert_eq!(
        tracker.action(&RuntimeEvent::Dictation(PipelineEvent::RecordingEnded {
            id: TranscriptId::new("t-4"),
            reason: AppError::audio("microphone unplugged"),
        })),
        CapsuleAction::ShowError
    );
    assert_eq!(
        tracker.action(&RuntimeEvent::Dictation(PipelineEvent::ModeInputReady {
            id: TranscriptId::new("t-4"),
            mode: ModeId::new("ask"),
            text: "Question?".to_owned(),
        })),
        CapsuleAction::Hide
    );
    assert_eq!(
        tracker.action(&RuntimeEvent::Dictation(PipelineEvent::Completed {
            outcome: Box::new(inserted_outcome(Some(ModeId::new("ask")), "Answer.")),
        })),
        CapsuleAction::Hide
    );
}

#[test]
fn background_runtime_failures_do_not_trigger_capsule_and_mark_from_shortcut_false() {
    let background_failures = [
        (
            AppError::permission_denied(
                Some(PermissionKind::Accessibility),
                "accessibility missing during startup",
            ),
            "permissionDenied",
            Some("accessibility"),
        ),
        (
            AppError::secret_missing("selected cloud model before adding key"),
            "secretMissing",
            None,
        ),
        (AppError::storage("prune failed"), "storage", None),
        (
            AppError::asr("background preload failed"),
            "asrEngine",
            None,
        ),
        (AppError::internal("background error"), "internal", None),
    ];
    for (error, expected_reason, expected_permission) in background_failures {
        let event = RuntimeEvent::Failed(error);
        assert_eq!(
            capsule_action(&event),
            CapsuleAction::None,
            "background failure must not show capsule: {event:?}"
        );
        assert_eq!(
            serde_json::to_value(DictationView::from(&event)).unwrap(),
            serde_json::json!({
                "kind": "error",
                "problem": {
                    "reason": expected_reason,
                    "permission": expected_permission,
                },
                "fromShortcut": false,
            })
        );
    }
}
