use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use audio::AudioStager;
use dictation_api::{AudioCaptureSession, AudioSource};
use dictation_types::{
    AppError, AppResult, AudioCaptureConfig, AudioChunk, AudioDevice, ErrorKind, InputLevel,
    PermissionKind, RecordingSource, UserSettings,
};

/// Routes each capture to the source chosen for that dictation so changing the setting never
/// interrupts a recording already under way, and optionally mirrors captured samples to an
/// incremental staging `.wav.part` file on disk for crash recovery.
pub(super) struct SelectedAudio {
    microphone: Arc<dyn AudioSource>,
    system_audio: Option<Arc<dyn AudioSource>>,
    active: Mutex<Option<RecordingSource>>,
    staging_path: Mutex<Option<PathBuf>>,
}

impl SelectedAudio {
    pub(super) fn new(
        microphone: Arc<dyn AudioSource>,
        system_audio: Option<Arc<dyn AudioSource>>,
    ) -> Self {
        Self {
            microphone,
            system_audio,
            active: Mutex::new(None),
            staging_path: Mutex::new(None),
        }
    }

    pub(super) fn select(&self, source: RecordingSource) {
        *self.active.lock().unwrap_or_else(PoisonError::into_inner) = Some(source);
    }

    pub(super) fn prepare_staging(&self, path: Option<PathBuf>) {
        let mut guard = self
            .staging_path
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(previous) = std::mem::replace(&mut *guard, path) {
            let _ = fs::remove_file(previous);
        }
    }

    /// Deletes and clears the active crash-recovery staging file once the dictation has either
    /// persisted its final recording or been cancelled.
    pub(super) fn discard_staging(&self) {
        if let Some(path) = self
            .staging_path
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            let _ = fs::remove_file(path);
        }
    }

    fn current(&self) -> AppResult<RecordingSource> {
        self.active
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .ok_or_else(|| AppError::validation("no recording source has been chosen"))
    }
}

struct StagingCaptureSession {
    inner: Box<dyn AudioCaptureSession>,
    stager: Option<AudioStager>,
}

impl StagingCaptureSession {
    fn mirror(&mut self, samples: &[f32]) {
        if let Some(stager) = &mut self.stager
            && let Err(error) = stager.append(samples)
        {
            log::warn!(
                target: "runtime",
                "Disabling crash-recovery staging for current recording after write error: {error}"
            );
            self.stager = None;
        }
    }
}

impl AudioCaptureSession for StagingCaptureSession {
    fn read_chunk(&mut self, timeout: Duration) -> AppResult<Option<AudioChunk>> {
        let chunk = self.inner.read_chunk(timeout)?;
        if let Some(chunk) = &chunk {
            self.mirror(&chunk.samples);
        }
        Ok(chunk)
    }

    fn stop(&mut self) -> AppResult<AudioChunk> {
        let result = self.inner.stop();
        if let Ok(rest) = &result {
            self.mirror(&rest.samples);
        }
        if let Some(stager) = self.stager.take()
            && let Err(error) = stager.close()
        {
            log::warn!(
                target: "runtime",
                "Could not flush crash-recovery staging file on stop: {error}"
            );
        }
        result
    }

    fn cancel(&mut self) -> AppResult<()> {
        if let Some(stager) = self.stager.take() {
            stager.discard();
        }
        self.inner.cancel()
    }

    fn is_active(&self) -> bool {
        self.inner.is_active()
    }

    fn interruption(&self) -> Option<AppError> {
        self.inner.interruption()
    }

    fn dropouts(&self) -> u32 {
        self.inner.dropouts()
    }

    fn level(&self) -> InputLevel {
        self.inner.level()
    }

    fn no_signal(&self) -> bool {
        self.inner.no_signal()
    }
}

pub(super) fn capture_config(
    source: RecordingSource,
    settings: &UserSettings,
    sample_rate_hz: u32,
    frame_duration_ms: u32,
) -> AudioCaptureConfig {
    let mut capture = AudioCaptureConfig::new(sample_rate_hz, frame_duration_ms);
    if source == RecordingSource::Microphone {
        capture.device_id = settings.preferred_device_id.clone();
        capture.fall_back_to_default = true;
    }
    capture
}

fn classify_system_audio_error(mut err: AppError) -> AppError {
    if err.kind == ErrorKind::PermissionDenied(None) {
        err.kind = ErrorKind::PermissionDenied(Some(PermissionKind::SystemAudio));
    }
    err
}

impl AudioSource for SelectedAudio {
    fn list_devices(&self) -> AppResult<Vec<AudioDevice>> {
        match self.current()? {
            RecordingSource::Microphone => self.microphone.list_devices(),
            RecordingSource::SystemAudio => self
                .system_audio
                .as_ref()
                .ok_or_else(|| AppError::unsupported("system audio capture is not available"))?
                .list_devices()
                .map_err(classify_system_audio_error),
        }
    }

    fn start_capture(&self, config: AudioCaptureConfig) -> AppResult<Box<dyn AudioCaptureSession>> {
        let rate = config.sample_rate_hz;
        let inner = match self.current()? {
            RecordingSource::Microphone => self.microphone.start_capture(config)?,
            RecordingSource::SystemAudio => self
                .system_audio
                .as_ref()
                .ok_or_else(|| AppError::unsupported("system audio capture is not available"))?
                .start_capture(config)
                .map_err(classify_system_audio_error)?,
        };
        let staging_path = self
            .staging_path
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let Some(path) = staging_path else {
            return Ok(inner);
        };
        let stager = match AudioStager::create(path, rate, 1) {
            Ok(stager) => Some(stager),
            Err(error) => {
                log::warn!(
                    target: "runtime",
                    "Could not create crash-recovery staging file: {error}"
                );
                None
            }
        };
        Ok(Box::new(StagingCaptureSession { inner, stager }))
    }
}
