//! Native raw keyboard capture commands and event payloads for recording shortcuts in settings.

use std::sync::atomic::{AtomicBool, Ordering};

use dictation_api::KeyCaptureListener;
use dictation_types::{AppResult, CapturedKey, KeyCaptureEvent, KeyCaptureNotice};
use runtime::DictationRuntime;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use super::platform::GlobeGuard;
use super::problem::{Problem, internal, problem};
use super::{Dictation, state};

pub(crate) const EVENT_NAME: &str = "shortcut-capture";

/// Serialized payload emitted on [`EVENT_NAME`] while native shortcut recording is active.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum ShortcutCaptureEvent {
    #[serde(rename_all = "camelCase")]
    Modifier {
        modifier: &'static str,
        pressed: bool,
        held_modifiers: Vec<&'static str>,
        repeat: bool,
    },
    #[serde(rename_all = "camelCase")]
    Key {
        key: String,
        pressed: bool,
        held_modifiers: Vec<&'static str>,
        repeat: bool,
    },
    Stopped,
}

impl From<&KeyCaptureNotice> for ShortcutCaptureEvent {
    fn from(notice: &KeyCaptureNotice) -> Self {
        match notice {
            KeyCaptureNotice::CaptureStopped => Self::Stopped,
            KeyCaptureNotice::Key(KeyCaptureEvent {
                key,
                pressed,
                held_modifiers,
                repeat,
            }) => {
                let held_modifiers = held_modifiers.iter().map(|m| m.as_str()).collect();
                match key {
                    CapturedKey::Modifier(modifier) => Self::Modifier {
                        modifier: modifier.as_str(),
                        pressed: *pressed,
                        held_modifiers,
                        repeat: *repeat,
                    },
                    CapturedKey::Key(code) => Self::Key {
                        key: code.name(),
                        pressed: *pressed,
                        held_modifiers,
                        repeat: *repeat,
                    },
                }
            }
        }
    }
}

/// Coordinates macOS Globe key suppression across saved standalone-Fn bindings, user-paused
/// global shortcuts, and active shortcut recording sessions so pressing Fn inside the recorder
/// never triggers the system Globe action while pausing shortcuts releases the Globe key.
#[derive(Default)]
pub(crate) struct RecordingGlobeState {
    fn_alone_bound: AtomicBool,
    user_paused: AtomicBool,
    recording: AtomicBool,
}

impl RecordingGlobeState {
    pub(crate) fn is_recording(&self) -> bool {
        self.recording.load(Ordering::Acquire)
    }

    pub(crate) fn is_user_paused(&self) -> bool {
        self.user_paused.load(Ordering::Acquire)
    }

    pub(crate) fn sync_bindings(&self, fn_alone_bound: bool, globe: Option<&dyn GlobeGuard>) {
        self.fn_alone_bound.store(fn_alone_bound, Ordering::Release);
        self.apply_guard(globe);
    }

    pub(crate) fn set_user_paused(&self, paused: bool, globe: Option<&dyn GlobeGuard>) {
        self.user_paused.store(paused, Ordering::Release);
        self.apply_guard(globe);
    }

    pub(crate) fn begin_recording(&self, globe: Option<&dyn GlobeGuard>) {
        self.recording.store(true, Ordering::Release);
        self.apply_guard(globe);
    }

    /// Atomically transitions an active recording session to inactive, returning `true` only once.
    pub(crate) fn claim_end(&self) -> bool {
        self.recording.swap(false, Ordering::AcqRel)
    }

    #[cfg(test)]
    pub(crate) fn end_recording(&self, globe: Option<&dyn GlobeGuard>) {
        if self.claim_end() {
            self.apply_guard(globe);
        }
    }

    pub(crate) fn clear(&self, globe: Option<&dyn GlobeGuard>) {
        self.fn_alone_bound.store(false, Ordering::Release);
        self.user_paused.store(false, Ordering::Release);
        self.recording.store(false, Ordering::Release);
        self.apply_guard(globe);
    }

    pub(crate) fn apply_guard(&self, globe: Option<&dyn GlobeGuard>) {
        let Some(globe) = globe else {
            return;
        };
        let hold_for_binding = self.fn_alone_bound.load(Ordering::Acquire)
            && !self.user_paused.load(Ordering::Acquire);
        if hold_for_binding || self.recording.load(Ordering::Acquire) {
            if let Err(error) = globe.hold() {
                log::warn!(
                    target: "voicedeck::shortcuts",
                    "The Globe key's own action stays on (kind={}): {error}",
                    error.kind.code()
                );
            }
        } else {
            globe.release();
        }
    }
}

/// Pauses or resumes global shortcuts on explicit user request (for example from the tray menu),
/// keeping the user pause state separate from temporary shortcut-recorder pauses.
pub(crate) fn set_user_shortcuts_paused(
    runtime: &DictationRuntime,
    recording_globe: &RecordingGlobeState,
    globe: Option<&dyn GlobeGuard>,
    paused: bool,
) -> AppResult<()> {
    let result = if recording_globe.is_recording() {
        Ok(())
    } else if paused {
        runtime.pause_shortcuts()
    } else {
        runtime.resume_shortcuts()
    };
    if result.is_ok() {
        recording_globe.set_user_paused(paused, globe);
    }
    result
}

/// Starts a shortcut recording session (pausing global shortcuts and starting native capture).
/// Keeps the session marked active even if native capture fails to start, because global
/// shortcuts stay paused while the recorder dialog falls back to web key listening.
pub(crate) fn begin_recording_session(
    runtime: &DictationRuntime,
    recording_globe: &RecordingGlobeState,
    globe: Option<&dyn GlobeGuard>,
    listener: KeyCaptureListener,
) -> AppResult<()> {
    recording_globe.begin_recording(globe);
    runtime.start_key_capture(listener)
}

/// Starts a web-only shortcut recording session by pausing global shortcuts (used on platforms
/// without native raw key capture).
pub(crate) fn begin_web_recording_session(
    runtime: &DictationRuntime,
    recording_globe: &RecordingGlobeState,
    globe: Option<&dyn GlobeGuard>,
) -> AppResult<()> {
    recording_globe.begin_recording(globe);
    runtime.pause_shortcuts()
}

fn finish_recording_once(
    runtime: &DictationRuntime,
    recording_globe: &RecordingGlobeState,
    globe: Option<&dyn GlobeGuard>,
) -> Option<AppResult<()>> {
    if !recording_globe.claim_end() {
        return None;
    }
    let result = if recording_globe.is_user_paused() {
        runtime.stop_key_capture_only()
    } else {
        runtime.stop_key_capture()
    };
    recording_globe.apply_guard(globe);
    Some(result)
}

/// Shared release path for ending shortcut recording from any trigger (cancel, Escape, closing
/// settings, window blur/hide, capture failure, or commit). Safe to call repeatedly: only the
/// first call stops capture, resumes global shortcuts, and restores the Globe key setting.
pub(crate) fn finish_recording(
    runtime: &DictationRuntime,
    recording_globe: &RecordingGlobeState,
    globe: Option<&dyn GlobeGuard>,
) -> AppResult<()> {
    finish_recording_once(runtime, recording_globe, globe).unwrap_or(Ok(()))
}

/// Ends an in-progress recording session if one is active, returning whether one was stopped.
pub(crate) fn stop_recording_if_active(
    runtime: &DictationRuntime,
    recording_globe: &RecordingGlobeState,
    globe: Option<&dyn GlobeGuard>,
) -> bool {
    finish_recording_once(runtime, recording_globe, globe).is_some()
}

fn stop_backend_if_active(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        if let Some(dictation) = app.try_state::<Dictation>() {
            stop_recording_if_active(
                &dictation.runtime,
                &dictation.recording_globe,
                dictation.globe.as_deref(),
            );
        }
    });
}

/// Stops an active recording session when the main window hides or loses focus so raw key
/// capture, paused global shortcuts, and any temporary Globe key hold never outlive the dialog.
pub(crate) fn stop_if_active(app: &AppHandle) {
    let Some(dictation) = app.try_state::<Dictation>() else {
        return;
    };
    if !dictation.recording_globe.is_recording() {
        return;
    }
    let _ = app.emit(EVENT_NAME, ShortcutCaptureEvent::Stopped);
    stop_backend_if_active(app);
}

/// Translates a platform capture notice for the frontend, always delivering it first and
/// triggering idempotent backend cleanup on [`KeyCaptureNotice::CaptureStopped`].
pub(crate) fn handle_capture_notice(
    notice: &KeyCaptureNotice,
    emit: impl FnOnce(ShortcutCaptureEvent),
    on_stopped: impl FnOnce(),
) {
    emit(ShortcutCaptureEvent::from(notice));
    if matches!(notice, KeyCaptureNotice::CaptureStopped) {
        on_stopped();
    }
}

/// Pauses global shortcuts and begins native raw key capture for the shortcut recorder dialog.
#[tauri::command]
pub(crate) async fn start_shortcut_recording(app: AppHandle) -> Result<(), Problem> {
    tauri::async_runtime::spawn_blocking(move || {
        let dictation = state(&app)?;
        let events = app.clone();
        begin_recording_session(
            &dictation.runtime,
            &dictation.recording_globe,
            dictation.globe.as_deref(),
            Box::new(move |notice| {
                handle_capture_notice(
                    &notice,
                    |view| {
                        let _ = events.emit(EVENT_NAME, view);
                    },
                    || stop_backend_if_active(&events),
                );
            }),
        )
        .map_err(problem)
    })
    .await
    .map_err(internal)?
}

/// Stops native raw key capture and resumes global shortcuts with the latest configured bindings.
#[tauri::command]
pub(crate) async fn stop_shortcut_recording(app: AppHandle) -> Result<(), Problem> {
    tauri::async_runtime::spawn_blocking(move || {
        let dictation = state(&app)?;
        finish_recording(
            &dictation.runtime,
            &dictation.recording_globe,
            dictation.globe.as_deref(),
        )
        .map_err(problem)
    })
    .await
    .map_err(internal)?
}

#[cfg(test)]
#[path = "key_capture_tests.rs"]
pub(super) mod tests;
