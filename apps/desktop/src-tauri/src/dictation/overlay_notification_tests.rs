use dictation_types::{
    AppError, InputLevel, InsertMethod, InsertOutcome, Languages, ModeId, PasteShortcut,
    PermissionKind, Transcript, TranscriptId,
};
use pipeline::{DictationOutcome, DictationState, PipelineEvent};
use runtime::{LlmUnavailableKind, ModeNotReadyReason, RuntimeEvent};

use crate::capsule::OverlayPosition;
use crate::i18n::locale_text_for;

use super::{
    CapsuleAction, CapsuleTracker, OverlayPrefs, OverlayRoute, capsule_action, route_overlay,
    shortcut_shared_notification,
};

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
fn route_overlay_forwards_configured_position_when_enabled() {
    for position in [OverlayPosition::Bottom, OverlayPosition::Top] {
        let prefs = OverlayPrefs {
            enabled: true,
            position,
        };
        let listening = RuntimeEvent::Listening(InputLevel::new());
        assert_eq!(
            route_overlay(
                prefs,
                capsule_action(&listening),
                &listening,
                Some(PasteShortcut::Standard),
                |key, values| locale_text_for("en", key, values),
            ),
            OverlayRoute::ShowWithLevel(position)
        );
        let err = RuntimeEvent::ModelMissing;
        assert_eq!(
            route_overlay(
                prefs,
                capsule_action(&err),
                &err,
                Some(PasteShortcut::Standard),
                |key, values| locale_text_for("en", key, values),
            ),
            OverlayRoute::ShowError(position)
        );
    }
}

#[test]
fn disabled_overlay_suppresses_capsule_and_routes_failures_to_localized_system_notifications() {
    let prefs = OverlayPrefs {
        enabled: false,
        position: OverlayPosition::Top,
    };

    for silent_event in [
        RuntimeEvent::Listening(InputLevel::new()),
        RuntimeEvent::Dictation(PipelineEvent::StateChanged {
            id: TranscriptId::new("t-1"),
            from: DictationState::Recording,
            to: DictationState::Processing,
        }),
        RuntimeEvent::Dictation(PipelineEvent::MicrophoneNoSignal {
            id: TranscriptId::new("t-1"),
            active: false,
        }),
        RuntimeEvent::Dictation(PipelineEvent::Completed {
            outcome: Box::new(inserted_outcome(None, "hello")),
        }),
        RuntimeEvent::Dictation(PipelineEvent::Cancelled {
            id: TranscriptId::new("t-1"),
        }),
        RuntimeEvent::Dictation(PipelineEvent::Failed {
            id: TranscriptId::new("t-ask"),
            error: AppError::network("raw-secret-network-error"),
            mode_id: Some(ModeId::new("ask")),
            text: Some("What time is it?".to_owned()),
            transcript: None,
            recorded_audio: None,
        }),
        RuntimeEvent::Failed(AppError::internal("raw-background-err")),
    ] {
        let mut tracker = CapsuleTracker::default();
        let action = tracker.action(&silent_event);
        assert_eq!(
            route_overlay(
                prefs,
                action,
                &silent_event,
                Some(PasteShortcut::Standard),
                |key, values| locale_text_for("en", key, values),
            ),
            OverlayRoute::None,
            "disabled overlay must stay silent for {silent_event:?}"
        );
    }

    let mut tracker = CapsuleTracker::default();
    let ended = RuntimeEvent::Dictation(PipelineEvent::RecordingEnded {
        id: TranscriptId::new("t-2"),
        reason: AppError::audio("raw-usb-disconnect"),
    });
    let ended_action = tracker.action(&ended);
    let ended_route = route_overlay(
        prefs,
        ended_action,
        &ended,
        Some(PasteShortcut::Standard),
        |key, values| locale_text_for("en", key, values),
    );
    assert!(matches!(ended_route, OverlayRoute::Notify(_)));
    let completed = RuntimeEvent::Dictation(PipelineEvent::Completed {
        outcome: Box::new(inserted_outcome(None, "partial")),
    });
    let completed_action = tracker.action(&completed);
    assert_eq!(completed_action, CapsuleAction::ShowError);
    assert_eq!(
        route_overlay(
            prefs,
            completed_action,
            &completed,
            Some(PasteShortcut::Standard),
            |key, values| locale_text_for("en", key, values),
        ),
        OverlayRoute::None
    );

    let copied_fallback = DictationOutcome {
        transcript: Transcript::new(
            TranscriptId::new("t-3"),
            "hello",
            Languages::parse("en").unwrap(),
        ),
        insert: Some(InsertOutcome::fallback_copied("raw-paste-reason", None)),
        mode_id: None,
        corrected: false,
        pre_correction_text: None,
        mode_applied: false,
        truncated: false,
        recorded_audio: None,
    };
    let notifiable_events = [
        RuntimeEvent::ModelMissing,
        RuntimeEvent::ModelUnavailable(AppError::model("RAW_MODEL_PATH")),
        RuntimeEvent::StartFailed(AppError::permission_denied(
            Some(PermissionKind::Microphone),
            "RAW_MIC_DENIED",
        )),
        RuntimeEvent::StartFailed(AppError::system_speech_unsupported_os_version("RAW_OS_ERR")),
        RuntimeEvent::ModeNotReady {
            mode: ModeId::new("translate"),
            reason: ModeNotReadyReason::TargetLanguageMissing,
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
            mode: ModeId::new("translate"),
            reason: ModeNotReadyReason::LlmModelUnavailable,
            unavailable: Some(LlmUnavailableKind::ModelNotReady),
            detail: None,
        },
        RuntimeEvent::Dictation(PipelineEvent::MicrophoneNoSignal {
            id: TranscriptId::new("t-mic"),
            active: true,
        }),
        RuntimeEvent::Dictation(PipelineEvent::Failed {
            id: TranscriptId::new("t-4"),
            error: AppError::injection("RAW_INJECT_ERR"),
            mode_id: None,
            text: Some("user text".to_owned()),
            transcript: None,
            recorded_audio: None,
        }),
        RuntimeEvent::Dictation(PipelineEvent::RecordingEnded {
            id: TranscriptId::new("t-5"),
            reason: AppError::audio("RAW_AUDIO_ERR"),
        }),
        RuntimeEvent::Dictation(PipelineEvent::Completed {
            outcome: Box::new(copied_fallback),
        }),
    ];
    for language in ["en", "zh-CN", "zh-TW"] {
        for event in &notifiable_events {
            let mut tracker = CapsuleTracker::default();
            let action = tracker.action(event);
            let route = route_overlay(
                prefs,
                action,
                event,
                Some(PasteShortcut::CtrlShiftV),
                |key, values| locale_text_for(language, key, values),
            );
            let OverlayRoute::Notify(message) = route else {
                panic!("expected system notification for {event:?} in {language}, got {route:?}");
            };
            assert!(!message.title.trim().is_empty(), "{language} {event:?}");
            assert!(!message.body.trim().is_empty(), "{language} {event:?}");
            assert!(
                !message.body.contains("{{"),
                "unresolved placeholder in {language}: {}",
                message.body
            );
            assert!(
                !message.body.contains("RAW_"),
                "leaked raw error in {language}: {}",
                message.body
            );
            assert!(
                !message.body.starts_with("errors.") && !message.body.starts_with("dictation."),
                "missing dictionary entry in {language}: {}",
                message.body
            );
        }
        let shared =
            shortcut_shared_notification(|key, values| locale_text_for(language, key, values));
        assert_eq!(shared.title, "VoiceDeck");
        assert!(!shared.body.trim().is_empty());
        assert!(!shared.body.starts_with("dictation."));
    }
}
