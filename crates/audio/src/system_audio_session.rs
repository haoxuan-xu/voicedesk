use std::sync::{Arc, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use dictation_api::AudioCaptureSession;
use dictation_types::{
    AppError, AppResult, AudioCaptureConfig, AudioChunk, DeviceId, ErrorKind, InputLevel,
};

use crate::system_audio_tap::{
    OpenedSystemAudio, SYSTEM_AUDIO_DEVICE_ID, SystemAudioBackend, SystemAudioDelivery,
    SystemAudioStream, TapTrouble,
};
use crate::{CaptureBuffer, CaptureTuning, ResampleTuning};

struct Closed;

impl SystemAudioStream for Closed {
    fn pause(&self) {}
}

struct ActiveStream {
    stream: Box<dyn SystemAudioStream>,
    delivery: Arc<SystemAudioDelivery>,
}

/// Format conversion runs on the reader's thread, never on the audio callback thread.
/// Unlike a microphone, quiet periods with no playback do not time out the session; only
/// an unrecoverable stream failure, a failed reopen after format/device changes, or
/// `max_recording_ms` ends capture by itself.
pub struct SystemAudioSession {
    backend: Arc<dyn SystemAudioBackend>,
    capture: CaptureTuning,
    /// `None` once stopped or cancelled.
    active: Option<ActiveStream>,
    buffer: CaptureBuffer,
    level: InputLevel,
    earlier_dropouts: u32,
    lost_since: Option<Instant>,
    last_failure: Option<AppError>,
    next_attempt: Option<Instant>,
    interruption: Option<AppError>,
}

impl SystemAudioSession {
    /// `capture` and `resampling` have already been validated by the caller.
    pub fn start(
        backend: Arc<dyn SystemAudioBackend>,
        capture: CaptureTuning,
        resampling: &ResampleTuning,
        config: &AudioCaptureConfig,
    ) -> AppResult<Self> {
        CaptureBuffer::check_output(config.sample_rate_hz, config.frame_duration_ms, resampling)?;
        if let Some(id) = config.device_id.as_ref().map(DeviceId::as_str)
            && id != SYSTEM_AUDIO_DEVICE_ID
            && !config.fall_back_to_default
        {
            return Err(AppError::not_found(format!(
                "system audio device '{id}' was not found"
            )));
        }

        let level = InputLevel::new();
        let opened = backend.open(&capture, level.clone())?;
        let buffer = CaptureBuffer::new(
            opened.sample_rate_hz,
            opened.channels,
            config.sample_rate_hz,
            config.frame_duration_ms,
            resampling,
        )?;
        Ok(Self {
            backend,
            capture,
            active: Some(ActiveStream {
                stream: opened.stream,
                delivery: opened.delivery,
            }),
            buffer,
            level,
            earlier_dropouts: 0,
            lost_since: None,
            last_failure: None,
            next_attempt: None,
            interruption: None,
        })
    }

    fn ended() -> AppError {
        AppError::audio("the recording has already ended")
    }

    fn delivery(&self) -> Option<&SystemAudioDelivery> {
        self.active.as_ref().map(|active| active.delivery.as_ref())
    }

    fn can_recover(&self) -> bool {
        self.interruption.is_none()
            && self.delivery().and_then(SystemAudioDelivery::trouble) == Some(TapTrouble::Reopen)
    }

    fn convert_arrived(&mut self) -> AppResult<()> {
        let Some(delivery) = self.delivery() else {
            return Ok(());
        };
        let samples = delivery.inbox().take_samples();
        if !samples.is_empty() {
            self.lost_since = None;
            self.next_attempt = None;
        }
        self.buffer.push(&samples)
    }

    fn patience(&self) -> Duration {
        Duration::from_millis(self.capture.stream_timeout_ms)
    }

    fn replace_stream(&mut self) -> AppResult<()> {
        let capture = &self.capture;
        let remaining = capture
            .max_recording_ms
            .saturating_sub(self.buffer.converted_ms());
        if remaining == 0 {
            return Err(AppError::timeout(format!(
                "the recording reached its maximum length of {} ms",
                capture.max_recording_ms
            )));
        }
        let shorter = |ms: u32| u32::try_from(remaining).map_or(ms, |left| ms.min(left));
        let tuning = CaptureTuning {
            max_recording_ms: remaining,
            level_window_ms: shorter(capture.level_window_ms),
            stream_timeout_ms: capture.stream_timeout_ms,
            no_signal_timeout_ms: capture.no_signal_timeout_ms,
            device_switch_poll_ms: capture.device_switch_poll_ms,
            reopen_interval_ms: capture.reopen_interval_ms,
        };

        if let Some(old) = self.active.as_mut() {
            old.stream.pause();
            old.stream = Box::new(Closed);
        }
        self.convert_arrived()?;

        let OpenedSystemAudio {
            stream,
            delivery,
            sample_rate_hz,
            channels,
        } = self.backend.open(&tuning, self.level.clone())?;
        self.buffer.switch_device(sample_rate_hz, channels)?;
        if let Some(old) = self.active.replace(ActiveStream { stream, delivery }) {
            self.earlier_dropouts = self
                .earlier_dropouts
                .saturating_add(old.delivery.inbox().dropouts())
                .saturating_add(1);
        }
        Ok(())
    }

    fn ended_because(reason: &AppError) -> AppError {
        AppError::new(
            reason.kind.clone(),
            format!("system audio stopped and recording could not go on: {reason}"),
        )
    }

    fn give_up(&mut self, reason: &AppError) {
        self.interruption = Some(Self::ended_because(reason));
        if let Some(active) = &self.active {
            active.stream.pause();
            active.delivery.inbox().interrupt(reason.clone());
        }
        self.level.set(0.0);
    }

    /// Returns `true` while still waiting to retry when `deadline` passes.
    fn recover(&mut self, deadline: Option<Instant>) -> AppResult<bool> {
        if !self.can_recover() {
            return Ok(false);
        }
        self.convert_arrived()?;
        let since = *self.lost_since.get_or_insert_with(Instant::now);
        let poll = Duration::from_millis(self.capture.device_switch_poll_ms);
        let reopen_interval = Duration::from_millis(self.capture.reopen_interval_ms);
        let give_up_at = since + self.patience();
        loop {
            let now = Instant::now();
            if now >= give_up_at {
                let reason = self.last_failure.take().unwrap_or_else(|| {
                    AppError::audio("system audio kept stopping and could not recover in time")
                });
                self.give_up(&reason);
                return Ok(false);
            }
            if let Some(at) = self.next_attempt.filter(|at| *at > now) {
                let wake = at.min(give_up_at);
                if let Some(deadline) = deadline.filter(|deadline| wake > *deadline) {
                    thread::sleep(deadline.saturating_duration_since(now));
                    return Ok(true);
                }
                thread::sleep(wake - now);
                continue;
            }
            match self.replace_stream() {
                Ok(()) => {
                    self.last_failure = None;
                    self.next_attempt = Some(Instant::now() + reopen_interval);
                    return Ok(false);
                }
                Err(err)
                    if matches!(
                        err.kind,
                        ErrorKind::Timeout
                            | ErrorKind::Unsupported
                            | ErrorKind::PermissionDenied(_)
                    ) =>
                {
                    self.give_up(&err);
                    return Ok(false);
                }
                Err(err) => {
                    self.last_failure = Some(err);
                    self.next_attempt = Some(Instant::now() + poll);
                }
            }
        }
    }

    fn close(&mut self) -> AppResult<Arc<SystemAudioDelivery>> {
        let active = self.active.take().ok_or_else(Self::ended)?;
        active.stream.pause();
        drop(active.stream);
        self.level.set(0.0);
        Ok(active.delivery)
    }
}

impl AudioCaptureSession for SystemAudioSession {
    fn read_chunk(&mut self, wait: Duration) -> AppResult<Option<AudioChunk>> {
        if self.active.is_none() {
            return Err(Self::ended());
        }
        let deadline = Instant::now().checked_add(wait);
        loop {
            if let Some(chunk) = self.buffer.take_chunk() {
                return Ok(Some(chunk));
            }
            self.convert_arrived()?;
            if let Some(chunk) = self.buffer.take_chunk() {
                return Ok(Some(chunk));
            }
            if self.recover(deadline)? {
                return Ok(None);
            }
            if let Some(chunk) = self.buffer.take_chunk() {
                return Ok(Some(chunk));
            }
            if self.interruption.is_some() {
                return Ok(None);
            }
            let remaining = match deadline {
                Some(deadline) => deadline.saturating_duration_since(Instant::now()),
                None => wait,
            };
            if remaining.is_zero() {
                return Ok(None);
            }
            let Some(delivery) = self.delivery() else {
                return Err(Self::ended());
            };
            let inbox = delivery.inbox();
            if !inbox.is_receiving() && !inbox.has_samples() {
                drop(inbox);
                if self.can_recover() {
                    continue;
                }
                return Ok(None);
            }
            let (inbox, _) = delivery
                .arrived
                .wait_timeout_while(inbox, remaining, |inbox| {
                    inbox.is_receiving() && !inbox.has_samples()
                })
                .unwrap_or_else(PoisonError::into_inner);
            drop(inbox);
        }
    }

    fn stop(&mut self) -> AppResult<AudioChunk> {
        let delivery = self.close()?;
        let samples = delivery.inbox().take_samples();
        self.buffer.push(&samples)?;
        self.buffer.finish()
    }

    fn cancel(&mut self) -> AppResult<()> {
        if let Ok(delivery) = self.close() {
            delivery.inbox().take_samples();
            self.buffer.discard();
        }
        Ok(())
    }

    fn is_active(&self) -> bool {
        self.active.is_some()
            && self.interruption.is_none()
            && (self.can_recover()
                || self
                    .delivery()
                    .is_some_and(|delivery| delivery.inbox().is_receiving()))
    }

    fn interruption(&self) -> Option<AppError> {
        if let Some(reason) = &self.interruption {
            return Some(reason.clone());
        }
        if self.can_recover() {
            return None;
        }
        self.delivery()
            .and_then(|delivery| delivery.inbox().interruption().cloned())
    }

    fn dropouts(&self) -> u32 {
        let current = self
            .delivery()
            .map_or(0, |delivery| delivery.inbox().dropouts());
        self.earlier_dropouts.saturating_add(current)
    }

    fn level(&self) -> InputLevel {
        self.level.clone()
    }
}
