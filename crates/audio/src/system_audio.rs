use std::fmt;
use std::sync::Arc;

use dictation_api::{AudioCaptureSession, AudioSource};
use dictation_types::{AppResult, AudioCaptureConfig, AudioDevice};

use crate::system_audio_session::SystemAudioSession;
use crate::system_audio_tap::SystemAudioBackend;
use crate::{CaptureTuning, ResampleTuning};

#[cfg(not(target_os = "macos"))]
use dictation_types::{AppError, InputLevel};

#[cfg(not(target_os = "macos"))]
use crate::system_audio_tap::OpenedSystemAudio;

#[cfg(not(target_os = "macos"))]
struct UnsupportedSystemAudioBackend;

#[cfg(not(target_os = "macos"))]
impl SystemAudioBackend for UnsupportedSystemAudioBackend {
    fn describe_device(&self) -> AppResult<AudioDevice> {
        Err(AppError::unsupported(
            "system audio capture is only supported on macOS 14.2 or later",
        ))
    }

    fn open(&self, _tuning: &CaptureTuning, _level: InputLevel) -> AppResult<OpenedSystemAudio> {
        Err(AppError::unsupported(
            "system audio capture is only supported on macOS 14.2 or later",
        ))
    }
}

/// Captures outgoing system audio independently from any microphone recording.
#[derive(Clone)]
pub struct SystemAudioSource {
    backend: Arc<dyn SystemAudioBackend>,
    resampling: ResampleTuning,
    capture: CaptureTuning,
}

impl fmt::Debug for SystemAudioSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SystemAudioSource")
            .field("resampling", &self.resampling)
            .field("capture", &self.capture)
            .finish_non_exhaustive()
    }
}

impl SystemAudioSource {
    pub fn new(resampling: ResampleTuning, capture: CaptureTuning) -> AppResult<Self> {
        #[cfg(target_os = "macos")]
        let backend: Arc<dyn SystemAudioBackend> =
            Arc::new(crate::system_audio_macos::MacosSystemAudioBackend);
        #[cfg(not(target_os = "macos"))]
        let backend: Arc<dyn SystemAudioBackend> = Arc::new(UnsupportedSystemAudioBackend);
        Self::with_backend(backend, resampling, capture)
    }

    pub fn with_backend(
        backend: Arc<dyn SystemAudioBackend>,
        resampling: ResampleTuning,
        capture: CaptureTuning,
    ) -> AppResult<Self> {
        resampling.validate()?;
        capture.validate()?;
        Ok(Self {
            backend,
            resampling,
            capture,
        })
    }
}

impl AudioSource for SystemAudioSource {
    fn list_devices(&self) -> AppResult<Vec<AudioDevice>> {
        Ok(vec![self.backend.describe_device()?])
    }

    fn start_capture(&self, config: AudioCaptureConfig) -> AppResult<Box<dyn AudioCaptureSession>> {
        Ok(Box::new(SystemAudioSession::start(
            Arc::clone(&self.backend),
            self.capture.clone(),
            &self.resampling,
            &config,
        )?))
    }
}
