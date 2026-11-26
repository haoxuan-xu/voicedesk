//! Coordinates the recording capsule, system notifications when the capsule is disabled, and the
//! floating ask-card overlay in response to runtime events.

use std::sync::{Mutex, OnceLock, PoisonError};

use dictation_types::{ErrorKind, ModeId, PasteShortcut};
use pipeline::{DictationState, PipelineEvent};
use runtime::{LlmUnavailableKind, ModeNotReadyReason, RuntimeEvent};
use serde::Deserialize;
use tauri::AppHandle;

use crate::capsule::OverlayPosition;
use crate::system_notification::{APP_NAME, NotificationMessage};

use super::problem::Problem;
use super::saved::ASK_MODE_ID;

const SYSTEM_HELPERS_FILE: &str = include_str!("../../../../../helpers/system-helpers.json");

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SystemHelpersConfig {
    minimum_macos_version: String,
}

fn minimum_macos_version() -> &'static str {
    static VERSION: OnceLock<String> = OnceLock::new();
    VERSION.get_or_init(|| {
        let parsed: SystemHelpersConfig = serde_json::from_str(SYSTEM_HELPERS_FILE)
            .expect("helpers/system-helpers.json is not valid JSON");
        let trimmed = parsed.minimum_macos_version.trim();
        trimmed.strip_suffix(".0").unwrap_or(trimmed).to_owned()
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OverlayPrefs {
    pub(crate) enabled: bool,
    pub(crate) position: OverlayPosition,
}

impl OverlayPrefs {
    pub(crate) fn initial() -> Self {
        let initial = crate::app_config().initial_settings;
        let position = initial
            .overlay_position
            .parse::<OverlayPosition>()
            .unwrap_or(OverlayPosition::Bottom);
        Self {
            enabled: initial.show_overlay,
            position,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum CapsuleAction {
    ShowWithLevel,
    StopLevel,
    Hide,
    ShowError,
    None,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum OverlayRoute {
    ShowWithLevel(OverlayPosition),
    StopLevel,
    Hide,
    ShowError(OverlayPosition),
    Notify(NotificationMessage),
    None,
}

#[derive(Debug, Default)]
pub(super) struct CapsuleTracker {
    recording_ended: bool,
}

impl CapsuleTracker {
    pub(super) fn action(&mut self, event: &RuntimeEvent) -> CapsuleAction {
        match event {
            RuntimeEvent::Listening(_) => {
                self.recording_ended = false;
                CapsuleAction::ShowWithLevel
            }
            RuntimeEvent::Dictation(PipelineEvent::StateChanged {
                to: DictationState::Processing,
                ..
            }) => CapsuleAction::StopLevel,
            RuntimeEvent::Dictation(PipelineEvent::ModeInputReady { mode, .. })
                if mode.as_str() == ASK_MODE_ID =>
            {
                self.recording_ended = false;
                CapsuleAction::Hide
            }
            RuntimeEvent::Dictation(PipelineEvent::Failed {
                mode_id: Some(mode),
                text: Some(text),
                ..
            }) if mode.as_str() == ASK_MODE_ID && !text.trim().is_empty() => {
                self.recording_ended = false;
                CapsuleAction::Hide
            }
            RuntimeEvent::Dictation(PipelineEvent::Failed { .. }) => {
                self.recording_ended = false;
                CapsuleAction::ShowError
            }
            RuntimeEvent::Dictation(PipelineEvent::RecordingEnded { .. }) => {
                self.recording_ended = true;
                CapsuleAction::ShowError
            }
            RuntimeEvent::Dictation(PipelineEvent::Completed { outcome }) => {
                let had_recording_ended = std::mem::take(&mut self.recording_ended);
                if outcome
                    .insert
                    .as_ref()
                    .is_some_and(|insert| insert.fallback_to_clipboard)
                {
                    CapsuleAction::None
                } else if had_recording_ended {
                    CapsuleAction::ShowError
                } else {
                    CapsuleAction::Hide
                }
            }
            RuntimeEvent::Dictation(PipelineEvent::Cancelled { .. }) => {
                self.recording_ended = false;
                CapsuleAction::Hide
            }
            RuntimeEvent::ModelMissing
            | RuntimeEvent::ModelUnavailable(_)
            | RuntimeEvent::ModeNotReady { .. }
            | RuntimeEvent::StartFailed(_) => {
                self.recording_ended = false;
                CapsuleAction::ShowError
            }
            _ => CapsuleAction::None,
        }
    }
}

fn describe_problem(
    problem: &Problem,
    translate: &impl Fn(&str, &[(&str, &str)]) -> String,
) -> String {
    if let Some(permission) = problem.permission() {
        return translate(&format!("errors.permissions.{permission}"), &[]);
    }
    translate(
        &format!("errors.{}", problem.reason()),
        &[("version", minimum_macos_version())],
    )
}

fn copied_notice_key(paste_shortcut: Option<PasteShortcut>) -> &'static str {
    if cfg!(target_os = "macos") {
        return "dictation.capsule.copiedCommandV";
    }
    match paste_shortcut {
        Some(PasteShortcut::CtrlShiftV) => "dictation.capsule.copiedCtrlShiftV",
        Some(PasteShortcut::ShiftInsert) => "dictation.capsule.copiedShiftInsert",
        Some(PasteShortcut::Standard) => "dictation.capsule.copiedCtrlV",
        None => "dictation.capsule.copied",
    }
}

pub(super) fn notification_for_event(
    event: &RuntimeEvent,
    paste_shortcut: Option<PasteShortcut>,
    translate: impl Fn(&str, &[(&str, &str)]) -> String,
) -> Option<NotificationMessage> {
    match event {
        RuntimeEvent::Dictation(PipelineEvent::Failed {
            mode_id: Some(mode),
            text: Some(text),
            ..
        }) if mode.as_str() == ASK_MODE_ID && !text.trim().is_empty() => None,
        RuntimeEvent::Dictation(PipelineEvent::Failed { error, .. }) => {
            let problem = Problem::from(error);
            let title_key = if problem.reason() == "textInjection" {
                "dictation.failed"
            } else {
                "dictation.error"
            };
            Some(NotificationMessage::new(
                translate(title_key, &[]),
                describe_problem(&problem, &translate),
            ))
        }
        RuntimeEvent::Dictation(PipelineEvent::RecordingEnded { reason, .. }) => {
            let problem = Problem::from(reason);
            Some(NotificationMessage::new(
                translate("dictation.error", &[]),
                describe_problem(&problem, &translate),
            ))
        }
        RuntimeEvent::Dictation(PipelineEvent::MicrophoneNoSignal { active: true, .. }) => {
            Some(NotificationMessage::new(
                APP_NAME,
                translate("dictation.capsule.microphoneNoSignal", &[]),
            ))
        }
        RuntimeEvent::Dictation(PipelineEvent::Completed { outcome }) => outcome
            .insert
            .as_ref()
            .is_some_and(|insert| insert.fallback_to_clipboard)
            .then(|| {
                NotificationMessage::new(
                    APP_NAME,
                    translate(copied_notice_key(paste_shortcut), &[]),
                )
            }),
        RuntimeEvent::ModelMissing => Some(NotificationMessage::new(
            translate("dictation.error", &[]),
            translate("dictation.modelMissing", &[]),
        )),
        RuntimeEvent::ModelUnavailable(error) => {
            let problem = Problem::from(error);
            Some(NotificationMessage::new(
                translate("dictation.error", &[]),
                describe_problem(&problem, &translate),
            ))
        }
        RuntimeEvent::ModeNotReady {
            mode,
            reason,
            unavailable,
            ..
        } => {
            let body_key = match (mode.as_str(), reason, unavailable) {
                (
                    _,
                    ModeNotReadyReason::LlmModelUnavailable,
                    Some(LlmUnavailableKind::ModelNotReady),
                ) => "dictation.modeNotReady.llmModelLoading",
                (ASK_MODE_ID, ModeNotReadyReason::LlmModelMissing, _) => {
                    "dictation.modeNotReady.ask.llmModelMissing"
                }
                (ASK_MODE_ID, ModeNotReadyReason::LlmModelUnavailable, _) => {
                    "dictation.modeNotReady.ask.llmModelUnavailable"
                }
                (_, ModeNotReadyReason::TargetLanguageMissing, _) => {
                    "dictation.modeNotReady.targetLanguageMissing"
                }
                (_, ModeNotReadyReason::LlmModelMissing, _) => {
                    "dictation.modeNotReady.llmModelMissing"
                }
                (_, ModeNotReadyReason::LlmModelUnavailable, _) => {
                    "dictation.modeNotReady.llmModelUnavailable"
                }
            };
            Some(NotificationMessage::new(
                translate("dictation.error", &[]),
                translate(body_key, &[]),
            ))
        }
        RuntimeEvent::StartFailed(error) => {
            let problem = Problem::from(error);
            Some(NotificationMessage::new(
                translate("dictation.error", &[]),
                describe_problem(&problem, &translate),
            ))
        }
        _ => None,
    }
}

pub(super) fn shortcut_shared_notification(
    translate: impl Fn(&str, &[(&str, &str)]) -> String,
) -> NotificationMessage {
    NotificationMessage::new(APP_NAME, translate("dictation.capsule.shared", &[]))
}

pub(super) fn route_overlay(
    prefs: OverlayPrefs,
    action: CapsuleAction,
    event: &RuntimeEvent,
    paste_shortcut: Option<PasteShortcut>,
    translate: impl Fn(&str, &[(&str, &str)]) -> String,
) -> OverlayRoute {
    if prefs.enabled {
        return match action {
            CapsuleAction::ShowWithLevel => OverlayRoute::ShowWithLevel(prefs.position),
            CapsuleAction::StopLevel => OverlayRoute::StopLevel,
            CapsuleAction::Hide => OverlayRoute::Hide,
            CapsuleAction::ShowError => OverlayRoute::ShowError(prefs.position),
            CapsuleAction::None => OverlayRoute::None,
        };
    }
    match notification_for_event(event, paste_shortcut, translate) {
        Some(message) => OverlayRoute::Notify(message),
        None => OverlayRoute::None,
    }
}

#[cfg(test)]
pub(super) fn capsule_action(event: &RuntimeEvent) -> CapsuleAction {
    CapsuleTracker::default().action(event)
}

/// The capsule shows while recording and transcribing, and while it tells how a dictation
/// ended; when disabled in settings, recording continues silently and failures or fallback
/// notices are delivered via the main window and system notifications instead.
pub(super) fn follow_in_capsule(
    app: &AppHandle,
    tracker: &Mutex<CapsuleTracker>,
    prefs: OverlayPrefs,
    paste_shortcut: Option<PasteShortcut>,
    event: &RuntimeEvent,
) {
    let action = tracker
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .action(event);
    match route_overlay(
        prefs,
        action,
        event,
        paste_shortcut,
        crate::i18n::locale_text,
    ) {
        OverlayRoute::ShowWithLevel(position) => {
            if let RuntimeEvent::Listening(level) = event {
                crate::capsule::show(app, position);
                crate::capsule::follow_level(app, level.clone());
            }
        }
        OverlayRoute::StopLevel => crate::capsule::stop_following_level(),
        OverlayRoute::Hide => crate::capsule::hide(app),
        OverlayRoute::ShowError(position) => {
            crate::capsule::stop_following_level();
            crate::capsule::show(app, position);
        }
        OverlayRoute::Notify(message) => {
            crate::capsule::stop_following_level();
            crate::system_notification::send(app, message);
        }
        OverlayRoute::None => {}
    }
}

/// Updates the interactive ask-card overlay across thinking, streaming, completion, error, and
/// cancellation events for Ask anything.
pub(super) fn follow_in_ask_card(app: &AppHandle, event: &RuntimeEvent) {
    match event {
        RuntimeEvent::Listening(_)
        | RuntimeEvent::DismissRequested
        | RuntimeEvent::Dictation(PipelineEvent::Cancelled { .. }) => {
            crate::ask_card::hide(app);
        }
        RuntimeEvent::Dictation(PipelineEvent::ModeInputReady { mode, text, .. })
            if mode.as_str() == ASK_MODE_ID =>
        {
            crate::ask_card::show_thinking(app, text.clone());
        }
        RuntimeEvent::Dictation(PipelineEvent::ModeOutputDelta { mode, delta, .. })
            if mode.as_str() == ASK_MODE_ID =>
        {
            crate::ask_card::append_delta(app, delta);
        }
        RuntimeEvent::Dictation(PipelineEvent::Completed { outcome })
            if outcome.mode_id.as_ref().map(ModeId::as_str) == Some(ASK_MODE_ID) =>
        {
            let answer = outcome.transcript.final_text.clone().unwrap_or_default();
            if answer.trim().is_empty() {
                crate::ask_card::hide(app);
            } else {
                crate::ask_card::show_done(
                    app,
                    outcome.transcript.raw_text.clone(),
                    answer,
                    outcome.truncated,
                );
            }
        }
        RuntimeEvent::Dictation(PipelineEvent::Failed {
            mode_id: Some(mode),
            error,
            text,
            ..
        }) if mode.as_str() == ASK_MODE_ID => {
            if let Some(question) = text.as_deref().map(str::trim).filter(|q| !q.is_empty()) {
                let can_open_settings = matches!(
                    error.kind,
                    ErrorKind::SecretMissing | ErrorKind::AuthenticationFailed
                );
                crate::ask_card::show_error(
                    app,
                    question.to_owned(),
                    Problem::from(error),
                    can_open_settings,
                );
            } else {
                crate::ask_card::hide(app);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
#[path = "overlay_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "overlay_notification_tests.rs"]
mod notification_tests;
