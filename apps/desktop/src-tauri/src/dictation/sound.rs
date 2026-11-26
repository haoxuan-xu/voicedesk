//! Desktop wiring and Tauri commands for output device enumeration, sound cue previews, and
//! system audio muting with crash recovery.

use std::path::Path;
use std::sync::Arc;

use audio::{AudioConfig, CpalSoundCuePlayer, SystemMuteGuard, SystemOutputMuteBackend};
use dictation_api::{SoundCuePlayer, SystemAudioMuter};
use dictation_types::{AppResult, DeviceId, SoundCue, SoundCuePlayback};
use tauri::{AppHandle, Manager};

use super::Dictation;
use super::problem::{Problem, problem};
use super::views::OutputDeviceView;

/// File in app data storing pre-mute system audio state so a crash or kill recovers on next start.
const MUTE_RECOVERY_FILE: &str = "audio-mute-state.json";

/// Builds the host system output muter and recovers any orphaned mute record left by a prior run.
pub(super) fn create_audio_muter(app_data_dir: &Path) -> Arc<dyn SystemAudioMuter> {
    Arc::new(SystemMuteGuard::new(
        SystemOutputMuteBackend::new(),
        app_data_dir.join(MUTE_RECOVERY_FILE),
    ))
}

/// Builds the cross-platform `cpal` sound cue player and output device lister.
pub(super) fn create_sound_cue_player(
    audio_config: &AudioConfig,
) -> AppResult<Arc<CpalSoundCuePlayer>> {
    Ok(Arc::new(CpalSoundCuePlayer::new(
        audio_config.resampling.clone(),
        audio_config.cues.clone(),
    )?))
}

/// Restores system audio output before exit if this run currently holds a mute.
pub(crate) fn restore_system_audio(app: &AppHandle) {
    if let Some(dictation) = app.try_state::<Dictation>()
        && let Err(error) = dictation.audio_muter.restore()
    {
        log::error!(
            target: "voicedeck::sound",
            "Could not restore system audio output while exiting (kind={}): {}",
            error.kind.code(),
            crate::app_behavior::format_error_chain(&error)
        );
    }
}

/// Lists available system audio output devices with their system names preserved verbatim.
#[tauri::command]
pub(crate) fn list_output_devices(app: AppHandle) -> Result<Vec<OutputDeviceView>, Problem> {
    let devices = super::state(&app)?
        .sound_cues
        .list_output_devices()
        .map_err(|error| {
            log::error!(
                target: "voicedeck::sound",
                "Could not list audio output devices (kind={}): {}",
                error.kind.code(),
                crate::app_behavior::format_error_chain(&error)
            );
            problem(error)
        })?;
    Ok(devices.iter().map(OutputDeviceView::from).collect())
}

/// Plays a short start cue asynchronously so settings changes (output device or volume) can be
/// auditioned immediately.
#[tauri::command]
pub(crate) fn preview_sound_cue(
    app: AppHandle,
    output_device: Option<String>,
    volume_percent: u8,
) -> Result<(), Problem> {
    let device_id = output_device
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(DeviceId::new);
    let playback = SoundCuePlayback::new(SoundCue::Start, device_id, volume_percent);
    super::state(&app)?
        .sound_cues
        .play(&playback, false)
        .map_err(|error| {
            log::warn!(
                target: "voicedeck::sound",
                "Could not play preview sound cue (kind={}): {}",
                error.kind.code(),
                crate::app_behavior::format_error_chain(&error)
            );
            problem(error)
        })
}
