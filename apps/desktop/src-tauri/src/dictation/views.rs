use std::collections::BTreeMap;

use dictation_types::{
    AudioDevice, DownloadProgress, HistoryEntry, InstallPhase, Language, LanguageMixing,
    ModelInstallState, ModelStatus, PasteShortcut, PermissionKind, PermissionReport,
    PermissionStatus,
};
use pipeline::{DictationState, PipelineEvent};
use runtime::{ModeNotReadyReason, RuntimeEvent};
use serde::Serialize;

use super::problem::{Problem, llm_unavailable_reason};
use super::saved::{ASK_MODE_ID, TRANSLATE_MODE_ID};

/// What the page hears about dictation, on the `dictation` event.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum DictationView {
    State {
        state: &'static str,
    },
    Partial {
        id: String,
        stable: String,
        pending: String,
    },
    LlmProcessing {
        mode: Option<String>,
    },
    RecordingEnded {
        problem: Problem,
    },
    MicrophoneNoSignal {
        active: bool,
    },
    #[serde(rename_all = "camelCase")]
    Completed {
        text: String,
        mode: Option<String>,
        copied: bool,
        paste_shortcut: Option<&'static str>,
    },
    Cancelled,
    Failed {
        problem: Problem,
        mode: Option<String>,
        text: Option<String>,
    },
    ModelMissing,
    ModelUnavailable {
        problem: Problem,
    },
    #[serde(rename_all = "camelCase")]
    ModeNotReady {
        mode: String,
        reason: &'static str,
        #[serde(skip_serializing_if = "Option::is_none")]
        unavailable_reason: Option<&'static str>,
    },
    ModelLoaded {
        model: String,
    },
    #[serde(rename_all = "camelCase")]
    Error {
        problem: Problem,
        from_shortcut: bool,
    },
    ShortcutsStopped,
    /// Another application watches keys, so the shortcut may answer there too.
    ShortcutShared,
}

impl DictationView {
    pub(crate) fn from_runtime_event(
        event: &RuntimeEvent,
        paste_shortcut: Option<PasteShortcut>,
    ) -> Self {
        match event {
            RuntimeEvent::Dictation(PipelineEvent::StateChanged { to, .. }) => Self::State {
                state: match to {
                    DictationState::Idle => "idle",
                    DictationState::Recording => "recording",
                    DictationState::Processing => "processing",
                },
            },
            RuntimeEvent::Dictation(PipelineEvent::Partial {
                id,
                stable,
                pending,
            }) => Self::Partial {
                id: id.as_str().to_owned(),
                stable: stable.clone(),
                pending: pending.clone(),
            },
            RuntimeEvent::Dictation(PipelineEvent::ModeInputReady { .. })
            | RuntimeEvent::Dictation(PipelineEvent::ModeOutputDelta { .. }) => Self::State {
                state: "processing",
            },
            RuntimeEvent::Dictation(PipelineEvent::LlmProcessing { mode, .. }) => {
                Self::LlmProcessing {
                    mode: mode.as_ref().map(|id| id.as_str().to_owned()),
                }
            }
            RuntimeEvent::Dictation(PipelineEvent::RecordingEnded { reason, .. }) => {
                Self::RecordingEnded {
                    problem: Problem::from(reason),
                }
            }
            RuntimeEvent::Dictation(PipelineEvent::MicrophoneNoSignal { active, .. }) => {
                Self::MicrophoneNoSignal { active: *active }
            }
            RuntimeEvent::Dictation(PipelineEvent::Completed { outcome }) => {
                let copied = outcome
                    .insert
                    .as_ref()
                    .is_some_and(|insert| insert.fallback_to_clipboard);
                Self::Completed {
                    text: outcome.transcript.final_text.clone().unwrap_or_default(),
                    mode: outcome.mode_id.as_ref().map(|id| id.as_str().to_owned()),
                    copied,
                    paste_shortcut: copied
                        .then(|| paste_shortcut.map(|shortcut| shortcut.as_str()))
                        .flatten(),
                }
            }
            RuntimeEvent::Dictation(PipelineEvent::Cancelled { .. }) => Self::Cancelled,
            RuntimeEvent::Dictation(PipelineEvent::Failed {
                error,
                mode_id,
                text,
                ..
            }) => Self::Failed {
                problem: Problem::from(error),
                mode: mode_id.as_ref().map(|id| id.as_str().to_owned()),
                text: text.clone(),
            },
            RuntimeEvent::ModelMissing => Self::ModelMissing,
            RuntimeEvent::ModelUnavailable(error) => Self::ModelUnavailable {
                problem: Problem::from(error),
            },
            RuntimeEvent::ModeNotReady {
                mode,
                reason,
                unavailable,
                detail,
            } => {
                if let Some(detail) = detail {
                    log::warn!("Mode '{mode}' not ready ({reason:?}, {unavailable:?}): {detail}");
                }
                Self::ModeNotReady {
                    mode: mode.as_str().to_owned(),
                    reason: match reason {
                        ModeNotReadyReason::TargetLanguageMissing => "targetLanguageMissing",
                        ModeNotReadyReason::LlmModelMissing => "llmModelMissing",
                        ModeNotReadyReason::LlmModelUnavailable => "llmModelUnavailable",
                    },
                    unavailable_reason: unavailable.map(llm_unavailable_reason),
                }
            }
            RuntimeEvent::ModelLoaded(model) => Self::ModelLoaded {
                model: model.as_str().to_owned(),
            },
            RuntimeEvent::StartFailed(error) => Self::Error {
                problem: Problem::from(error),
                from_shortcut: true,
            },
            RuntimeEvent::Failed(error) => Self::Error {
                problem: Problem::from(error),
                from_shortcut: false,
            },
            RuntimeEvent::ShortcutsStopped => Self::ShortcutsStopped,
            RuntimeEvent::DismissRequested => Self::State { state: "idle" },
            RuntimeEvent::Listening(_) => Self::State { state: "recording" },
        }
    }
}

impl From<&RuntimeEvent> for DictationView {
    fn from(event: &RuntimeEvent) -> Self {
        Self::from_runtime_event(event, None)
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum LanguageMixingView {
    One,
    FirstOnly,
    AutoDetectOne,
    #[serde(rename_all = "camelCase")]
    Mixed {
        max_languages: Option<usize>,
    },
    MixedWithinGroups {
        groups: Vec<Vec<String>>,
    },
}

impl From<&LanguageMixing> for LanguageMixingView {
    fn from(mixing: &LanguageMixing) -> Self {
        match mixing {
            LanguageMixing::OnePerUtterance => Self::One,
            LanguageMixing::FirstOnly => Self::FirstOnly,
            LanguageMixing::AutoDetectOne => Self::AutoDetectOne,
            LanguageMixing::Mixed { max_languages } => Self::Mixed {
                max_languages: *max_languages,
            },
            LanguageMixing::MixedWithinGroups(groups) => Self::MixedWithinGroups {
                groups: groups
                    .iter()
                    .map(|group| group.iter().map(Language::code).collect())
                    .collect(),
            },
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ModelView {
    id: String,
    name: String,
    engine: String,
    provided_by_system: bool,
    runs_in_cloud: bool,
    secret_key: Option<String>,
    group: Option<String>,
    size_bytes: u64,
    files: Vec<String>,
    languages: Vec<String>,
    locale_map: Option<BTreeMap<String, String>>,
    language_mixing: Option<LanguageMixingView>,
    supports_hotwords: bool,
    /// `notInstalled`, `downloading`, `paused`, `installed`, `needsSecret` or `corrupted`.
    state: &'static str,
    downloaded_bytes: u64,
}

impl From<&ModelStatus> for ModelView {
    fn from(status: &ModelStatus) -> Self {
        let model = &status.descriptor;
        let caps = if model.runs_in_cloud {
            asr_cloud::capabilities_of(model).ok()
        } else {
            asr_local::capabilities_of(model).ok()
        };
        let language_mixing = caps
            .as_ref()
            .map(|caps| LanguageMixingView::from(&caps.language_mixing));
        let supports_hotwords = caps.as_ref().is_some_and(|caps| caps.supports_hotwords);
        let secret_key = model.runs_in_cloud.then(|| {
            model
                .engine_setting(asr_cloud::model_facts::SECRET_KEY)
                .map(ToOwned::to_owned)
        });
        let locale_map = {
            let map = asr_local::locale_mappings(model);
            (!map.is_empty()).then_some(map)
        };
        let (state, downloaded_bytes) = match &status.state {
            ModelInstallState::NotInstalled => ("notInstalled", 0),
            ModelInstallState::Downloading {
                downloaded_bytes, ..
            } => ("downloading", *downloaded_bytes),
            ModelInstallState::Paused {
                downloaded_bytes, ..
            } => ("paused", *downloaded_bytes),
            ModelInstallState::Installed { .. } => ("installed", model.size_bytes()),
            ModelInstallState::NeedsSecret => ("needsSecret", 0),
            ModelInstallState::Corrupted { .. } => ("corrupted", 0),
        };
        Self {
            id: model.id.as_str().to_owned(),
            name: model.name.clone(),
            engine: model.engine.as_str().to_owned(),
            provided_by_system: model.provided_by_system,
            runs_in_cloud: model.runs_in_cloud,
            secret_key: secret_key.flatten(),
            group: model.group.clone(),
            size_bytes: model.size_bytes(),
            files: model.files.iter().map(|file| file.path.clone()).collect(),
            languages: model.supported_languages.iter().map(|l| l.code()).collect(),
            locale_map,
            language_mixing,
            supports_hotwords,
            state,
            downloaded_bytes,
        }
    }
}

/// On the `model-progress` event.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProgressView {
    model: String,
    phase: &'static str,
    downloaded_bytes: u64,
    total_bytes: u64,
}

impl From<&DownloadProgress> for ProgressView {
    fn from(progress: &DownloadProgress) -> Self {
        Self {
            model: progress.model_id.as_str().to_owned(),
            phase: match progress.phase {
                InstallPhase::Downloading => "downloading",
                InstallPhase::Verifying => "verifying",
                InstallPhase::Unpacking => "unpacking",
            },
            downloaded_bytes: progress.downloaded_bytes,
            total_bytes: progress.total_bytes,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct MicrophoneView {
    id: String,
    name: String,
    is_default: bool,
}

impl From<&AudioDevice> for MicrophoneView {
    fn from(device: &AudioDevice) -> Self {
        Self {
            id: device.id.as_str().to_owned(),
            name: device.name.clone(),
            is_default: device.is_default,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OutputDeviceView {
    id: String,
    name: String,
    is_default: bool,
}

impl From<&AudioDevice> for OutputDeviceView {
    fn from(device: &AudioDevice) -> Self {
        Self {
            id: device.id.as_str().to_owned(),
            name: device.name.clone(),
            is_default: device.is_default,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PermissionView {
    /// `microphone`, `accessibility`, `inputMonitoring`, `systemAudio`,
    /// `portalGlobalShortcuts` or `portalRemoteInput`.
    kind: &'static str,
    /// `granted`, `denied`, `notDetermined` or `restricted`.
    status: &'static str,
}

pub(crate) fn permission_views(report: &PermissionReport) -> Vec<PermissionView> {
    report
        .permissions
        .iter()
        .map(|(kind, status)| PermissionView {
            kind: permission_name(*kind),
            status: match status {
                PermissionStatus::Granted => "granted",
                PermissionStatus::Denied => "denied",
                PermissionStatus::NotDetermined => "notDetermined",
                PermissionStatus::Restricted => "restricted",
            },
        })
        .collect()
}

pub(crate) fn permission_name(kind: PermissionKind) -> &'static str {
    match kind {
        PermissionKind::Microphone => "microphone",
        PermissionKind::Accessibility => "accessibility",
        PermissionKind::InputMonitoring => "inputMonitoring",
        PermissionKind::SystemAudio => "systemAudio",
        PermissionKind::PortalGlobalShortcuts => "portalGlobalShortcuts",
        PermissionKind::PortalRemoteInput => "portalRemoteInput",
    }
}

/// A kept dictation or mode entry as the history page lists it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct HistoryView {
    pub(crate) id: String,
    /// `dictation`, `translate`, or `ask`.
    pub(crate) kind: String,
    pub(crate) text: String,
    /// Original recognised text before translation; `None` for plain dictation and ask entries.
    pub(crate) original_text: Option<String>,
    /// Answer returned by the language model for ask entries; `None` when unanswered or other modes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) answer: Option<String>,
    pub(crate) created_at: u64,
    pub(crate) duration_ms: u64,
    pub(crate) has_audio: bool,
    /// Lowercase file extension of the saved recording (for example `"wav"` or `"mp3"`), when kept.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) audio_extension: Option<String>,
    pub(crate) inserted: bool,
    /// Stable failure category code when the dictation produced no text (for example an ASR error
    /// or an interrupted crash-recovered recording) while keeping audio for manual re-transcription.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) failed_reason: Option<String>,
}

fn audio_extension_of(audio_path: Option<&str>) -> Option<String> {
    let path = std::path::Path::new(audio_path?);
    path.extension()
        .and_then(|ext| ext.to_str())
        .filter(|ext| !ext.is_empty())
        .map(str::to_ascii_lowercase)
}

impl From<&HistoryEntry> for HistoryView {
    fn from(entry: &HistoryEntry) -> Self {
        let audio_extension = audio_extension_of(entry.audio_path.as_deref());
        let effective = entry.transcript.effective_text().to_owned();
        let failed_reason = (effective.trim().is_empty() && !entry.inserted).then(|| {
            entry
                .primary_failure_kind
                .clone()
                .unwrap_or_else(|| "unknown".to_owned())
        });
        if entry.mode_id.as_str() == ASK_MODE_ID {
            let question = entry.transcript.raw_text.trim();
            let answer_text = entry
                .transcript
                .final_text
                .as_deref()
                .map(str::trim)
                .filter(|text| !text.is_empty());
            let (text, answer) = if entry.inserted && !question.is_empty() && answer_text.is_some()
            {
                (
                    entry.transcript.raw_text.clone(),
                    entry.transcript.final_text.clone(),
                )
            } else {
                (effective, None)
            };
            return Self {
                id: entry.id.as_str().to_owned(),
                kind: entry.mode_id.as_str().to_owned(),
                text,
                original_text: None,
                answer,
                created_at: entry.created_at_ms,
                duration_ms: entry.transcript.audio_duration_ms,
                has_audio: entry.audio_path.is_some(),
                audio_extension,
                inserted: entry.inserted,
                failed_reason,
            };
        }
        let original_text = (entry.mode_id.as_str() == TRANSLATE_MODE_ID
            && !entry.transcript.raw_text.trim().is_empty()
            && (entry.inserted || entry.transcript.raw_text.trim() != effective.trim()))
        .then(|| entry.transcript.raw_text.clone());
        Self {
            id: entry.id.as_str().to_owned(),
            kind: entry.mode_id.as_str().to_owned(),
            text: effective,
            original_text,
            answer: None,
            created_at: entry.created_at_ms,
            duration_ms: entry.transcript.audio_duration_ms,
            has_audio: entry.audio_path.is_some(),
            audio_extension,
            inserted: entry.inserted,
            failed_reason,
        }
    }
}

#[cfg(test)]
#[path = "views_tests.rs"]
mod tests;
