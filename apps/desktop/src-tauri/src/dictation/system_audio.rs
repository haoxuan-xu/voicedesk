//! Reports whether system audio capture is supported on this machine.

use dictation_api::AudioSource;
use dictation_types::ErrorKind;
use serde::Serialize;

use super::problem::system_audio_unavailable_reason;
use super::*;

/// Why system audio capture cannot be selected on this machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum SystemAudioUnavailableKind {
    /// Host operating system version does not provide process taps.
    UnsupportedOsVersion,
    /// Host operating system does not support system audio capture.
    UnsupportedPlatform,
    /// Unexpected failure while checking system audio support.
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SystemAudioAvailabilityView {
    pub(crate) available: bool,
    pub(crate) unavailable_reason: Option<&'static str>,
}

/// Checks support via `list_devices`, which verifies Core Audio tap symbols without creating a
/// tap or triggering a system permission prompt.
pub(crate) fn availability_of(source: &dyn AudioSource) -> SystemAudioAvailabilityView {
    availability_of_for(source, cfg!(target_os = "macos"))
}

fn availability_of_for(
    source: &dyn AudioSource,
    platform_supported: bool,
) -> SystemAudioAvailabilityView {
    match source.list_devices() {
        Ok(_) => SystemAudioAvailabilityView {
            available: true,
            unavailable_reason: None,
        },
        Err(error) => {
            log::warn!(
                "System audio is unavailable (kind={}): {error}",
                error.kind.code()
            );
            let kind = match error.kind {
                ErrorKind::Unsupported if platform_supported => {
                    SystemAudioUnavailableKind::UnsupportedOsVersion
                }
                ErrorKind::Unsupported => SystemAudioUnavailableKind::UnsupportedPlatform,
                _ => SystemAudioUnavailableKind::Other,
            };
            SystemAudioAvailabilityView {
                available: false,
                unavailable_reason: Some(system_audio_unavailable_reason(kind)),
            }
        }
    }
}

#[tauri::command]
pub(crate) fn system_audio_availability(
    app: AppHandle,
) -> Result<SystemAudioAvailabilityView, Problem> {
    let source = Arc::clone(&state(&app)?.system_audio);
    Ok(availability_of(&*source))
}

#[cfg(test)]
mod tests {
    use dictation_api::AudioCaptureSession;
    use dictation_types::{AudioCaptureConfig, AudioDevice, DeviceId};
    use serde_json::json;

    use super::*;

    struct StubSource(AppResult<Vec<AudioDevice>>);

    impl AudioSource for StubSource {
        fn list_devices(&self) -> AppResult<Vec<AudioDevice>> {
            self.0.clone()
        }

        fn start_capture(
            &self,
            _config: AudioCaptureConfig,
        ) -> AppResult<Box<dyn AudioCaptureSession>> {
            Err(AppError::unsupported("not used in availability test"))
        }
    }

    #[test]
    fn available_source_serializes_as_available_with_no_reason() {
        let source = StubSource(Ok(vec![AudioDevice::new(
            DeviceId::new("system-audio"),
            "System Audio",
            0,
            2,
        )]));
        let view = availability_of(&source);
        assert_eq!(
            serde_json::to_value(view).unwrap(),
            json!({
                "available": true,
                "unavailableReason": null,
            })
        );
    }

    #[test]
    fn unsupported_source_maps_to_unsupported_os_version_without_raw_message() {
        let source = StubSource(Err(AppError::unsupported(
            "internal English diagnostic text",
        )));
        let view = availability_of_for(&source, true);
        assert_eq!(
            serde_json::to_value(view).unwrap(),
            json!({
                "available": false,
                "unavailableReason": "unsupportedOsVersion",
            })
        );
    }

    #[test]
    fn unsupported_source_reports_unsupported_platform_when_platform_lacks_system_audio() {
        let source = StubSource(Err(AppError::unsupported(
            "system audio capture is only supported on macOS 14.2 or later",
        )));
        let view = availability_of_for(&source, false);
        assert_eq!(
            serde_json::to_value(view).unwrap(),
            json!({
                "available": false,
                "unavailableReason": "unsupportedPlatform",
            })
        );
    }

    #[test]
    fn availability_of_matches_host_platform_support() {
        let source = StubSource(Err(AppError::unsupported("unsupported")));
        let expected = if cfg!(target_os = "macos") {
            "unsupportedOsVersion"
        } else {
            "unsupportedPlatform"
        };
        let view = availability_of(&source);
        assert_eq!(
            serde_json::to_value(view).unwrap(),
            json!({
                "available": false,
                "unavailableReason": expected,
            })
        );
    }

    #[test]
    fn other_errors_map_to_other_reason() {
        let source = StubSource(Err(AppError::audio("unexpected HAL error")));
        let view = availability_of(&source);
        assert_eq!(
            serde_json::to_value(view).unwrap(),
            json!({
                "available": false,
                "unavailableReason": "other",
            })
        );
    }
}
