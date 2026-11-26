//! Coordinates mute-while-recording and start/stop/error sound cues across a dictation run.

use std::error::Error;
use std::sync::{Arc, Mutex, PoisonError};

use dictation_api::{SoundCuePlayer, SystemAudioMuter};
use dictation_types::{DeviceId, RecordingSource, SoundCue, SoundCuePlayback, UserSettings};

fn format_error_chain(error: &(dyn Error + 'static)) -> String {
    let mut chain = error.to_string();
    let mut current = error.source();
    while let Some(source) = current {
        chain.push_str(": ");
        chain.push_str(&source.to_string());
        current = source.source();
    }
    chain
}

#[derive(Debug, Clone, Default)]
struct SoundPreferences {
    mute_while_recording: bool,
    cue_enabled: bool,
    output_device_id: Option<DeviceId>,
    cue_volume_percent: Option<u8>,
}

#[derive(Debug, Default)]
struct SoundState {
    prefs: SoundPreferences,
    muted_for_recording: bool,
    recording_interrupted: bool,
    error_played_for_run: bool,
}

pub(super) struct SoundController {
    muter: Option<Arc<dyn SystemAudioMuter>>,
    cues: Option<Arc<dyn SoundCuePlayer>>,
    state: Mutex<SoundState>,
}

impl SoundController {
    pub(super) fn new(
        muter: Option<Arc<dyn SystemAudioMuter>>,
        cues: Option<Arc<dyn SoundCuePlayer>>,
    ) -> Self {
        Self {
            muter,
            cues,
            state: Mutex::new(SoundState::default()),
        }
    }

    pub(super) fn update_preferences(&self, settings: &UserSettings) {
        let should_restore = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.prefs = SoundPreferences {
                mute_while_recording: settings.mute_other_audio_while_recording,
                cue_enabled: settings.sound_cue_enabled,
                output_device_id: settings.output_device_id.clone(),
                cue_volume_percent: settings.sound_cue_volume,
            };
            if state.muted_for_recording && !settings.mute_other_audio_while_recording {
                state.muted_for_recording = false;
                true
            } else {
                false
            }
        };
        if should_restore {
            self.call_restore("settings update disabled mute-while-recording");
        }
    }

    /// Plays the blocking start cue first (so it is audible even when mute-while-recording is
    /// enabled and finishes before capture begins), then mutes system output when enabled for
    /// microphone recording.
    pub(super) fn before_recording_start(&self, source: RecordingSource) {
        let prefs = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.recording_interrupted = false;
            state.error_played_for_run = false;
            state.prefs.clone()
        };
        self.play_cue_with_prefs(&prefs, SoundCue::Start, true);

        if prefs.mute_while_recording
            && source == RecordingSource::Microphone
            && let Some(muter) = &self.muter
        {
            match muter.mute() {
                Ok(()) => {
                    let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                    state.muted_for_recording = true;
                }
                Err(error) => {
                    log::error!(
                        target: "voicedeck::sound",
                        "Could not mute system audio output before recording (kind={}): {}",
                        error.kind.code(),
                        format_error_chain(&error)
                    );
                }
            }
        }
    }

    /// Plays an error cue when a shortcut cannot start recording before capture opens.
    pub(super) fn on_pre_start_rejected(&self) {
        let prefs = self.current_prefs();
        self.play_cue_with_prefs(&prefs, SoundCue::Error, false);
    }

    /// Restores any mute applied for this attempt and plays the error cue when capture fails to
    /// open.
    pub(super) fn on_start_failed(&self) {
        self.restore_mute_if_held("capture start failed");
        let prefs = self.current_prefs();
        self.play_cue_with_prefs(&prefs, SoundCue::Error, false);
    }

    /// Marks the active recording as interrupted (for example device loss) so leaving Recording
    /// plays an error cue instead of a normal stop cue.
    pub(super) fn on_recording_interrupted(&self) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.recording_interrupted = true;
    }

    /// Called once audio capture has stopped and the pipeline moves into Processing: restores
    /// system audio output first so the stop or error cue is audible immediately.
    pub(super) fn on_recording_stopped_for_processing(&self) {
        self.restore_mute_if_held("recording stopped");
        let (prefs, cue) = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            let interrupted = std::mem::take(&mut state.recording_interrupted);
            let cue = if interrupted {
                state.error_played_for_run = true;
                SoundCue::Error
            } else {
                SoundCue::Stop
            };
            (state.prefs.clone(), cue)
        };
        self.play_cue_with_prefs(&prefs, cue, false);
    }

    /// Called when an active recording is cancelled: capture has already stopped, so restore
    /// system output first and then play the stop cue.
    pub(super) fn on_recording_cancelled(&self) {
        self.restore_mute_if_held("recording cancelled");
        let prefs = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.recording_interrupted = false;
            state.error_played_for_run = false;
            state.prefs.clone()
        };
        self.play_cue_with_prefs(&prefs, SoundCue::Stop, false);
    }

    /// Safety restoration hook on cancellation events without emitting a duplicate cue.
    pub(super) fn ensure_restored_after_cancel(&self) {
        self.restore_mute_if_held("dictation cancelled");
    }

    /// Ensures system output is restored and plays the error cue unless already played for this
    /// dictation run.
    pub(super) fn on_dictation_failed(&self) {
        self.restore_mute_if_held("dictation failed");
        let maybe_prefs = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            state.recording_interrupted = false;
            if state.error_played_for_run {
                None
            } else {
                state.error_played_for_run = true;
                Some(state.prefs.clone())
            }
        };
        if let Some(prefs) = maybe_prefs {
            self.play_cue_with_prefs(&prefs, SoundCue::Error, false);
        }
    }

    /// Safety restoration hook on completion and resets per-run cue deduplication flags.
    pub(super) fn on_dictation_completed(&self) {
        self.restore_mute_if_held("dictation completed");
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.recording_interrupted = false;
        state.error_played_for_run = false;
    }

    fn current_prefs(&self) -> SoundPreferences {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .prefs
            .clone()
    }

    fn restore_mute_if_held(&self, reason: &str) {
        let was_muted = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            std::mem::take(&mut state.muted_for_recording)
        };
        if was_muted {
            self.call_restore(reason);
        }
    }

    fn call_restore(&self, reason: &str) {
        if let Some(muter) = &self.muter
            && let Err(error) = muter.restore()
        {
            log::error!(
                target: "voicedeck::sound",
                "Could not restore system audio output after {reason} (kind={}): {}",
                error.kind.code(),
                format_error_chain(&error)
            );
        }
    }

    fn play_cue_with_prefs(&self, prefs: &SoundPreferences, cue: SoundCue, blocking: bool) {
        if !prefs.cue_enabled {
            return;
        }
        let Some(volume_percent) = prefs.cue_volume_percent else {
            return;
        };
        if volume_percent == 0 {
            return;
        }
        let Some(cues) = &self.cues else {
            return;
        };
        let playback = SoundCuePlayback::new(cue, prefs.output_device_id.clone(), volume_percent);
        if let Err(error) = cues.play(&playback, blocking) {
            log::warn!(
                target: "voicedeck::sound",
                "Could not play sound cue '{cue}' (blocking={blocking}, kind={}): {}",
                error.kind.code(),
                format_error_chain(&error)
            );
        }
    }
}
