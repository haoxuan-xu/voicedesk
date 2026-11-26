//! Platform boundary for capturing system audio, kept free of OS bindings so tests can replace it.

use std::fmt::Display;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use dictation_types::{AppError, AppResult, AudioDevice, InputLevel};

use crate::{CaptureTuning, DeviceInbox};

pub const SYSTEM_AUDIO_DEVICE_ID: &str = "system-audio";
pub const SYSTEM_AUDIO_DEVICE_NAME: &str = "System Audio";

/// What a problem reported by the system tap means for the recording.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TapTrouble {
    /// The stream continues; the glitch is counted as a dropout.
    Glitch,
    /// The stream stopped or its format changed: close it and open a fresh tap.
    Reopen,
    /// Capture cannot continue; keep what was recorded before the failure.
    Lost,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Shared between the audio callback thread and the session reader.
pub struct SystemAudioDelivery {
    inbox: Mutex<DeviceInbox>,
    pub(crate) arrived: Condvar,
    trouble: Mutex<Option<TapTrouble>>,
}

impl SystemAudioDelivery {
    pub fn new(
        sample_rate_hz: u32,
        channels: u16,
        tuning: &CaptureTuning,
        level: InputLevel,
    ) -> AppResult<Arc<Self>> {
        Ok(Arc::new(Self {
            inbox: Mutex::new(DeviceInbox::new(sample_rate_hz, channels, tuning, level)?),
            arrived: Condvar::new(),
            trouble: Mutex::new(None),
        }))
    }

    pub(crate) fn inbox(&self) -> MutexGuard<'_, DeviceInbox> {
        lock(&self.inbox)
    }

    /// Takes interleaved samples already scaled to -1..=1 and wakes the reader.
    pub fn push(&self, samples: impl IntoIterator<Item = f32>) {
        self.inbox().push(samples);
        self.arrived.notify_all();
    }

    pub fn report(&self, trouble: TapTrouble, problem: impl Display) {
        self.report_error(
            trouble,
            AppError::audio(format!("system audio stopped: {problem}")),
        );
    }

    /// A glitch is counted and the stream keeps running; anything else interrupts the inbox,
    /// preserving the first trouble and reason.
    pub fn report_error(&self, trouble: TapTrouble, error: AppError) {
        let mut inbox = self.inbox();
        if trouble == TapTrouble::Glitch {
            inbox.note_dropout();
        } else {
            if inbox.is_receiving() {
                *lock(&self.trouble) = Some(trouble);
            }
            inbox.interrupt(error);
        }
        drop(inbox);
        self.arrived.notify_all();
    }

    pub fn trouble(&self) -> Option<TapTrouble> {
        *lock(&self.trouble)
    }
}

/// Dropping it stops and destroys the underlying tap resources.
pub trait SystemAudioStream: Send {
    /// Stops callbacks without yet tearing down the underlying tap.
    fn pause(&self);
}

pub struct OpenedSystemAudio {
    pub stream: Box<dyn SystemAudioStream>,
    pub delivery: Arc<SystemAudioDelivery>,
    pub sample_rate_hz: u32,
    pub channels: u16,
}

pub trait SystemAudioBackend: Send + Sync {
    fn describe_device(&self) -> AppResult<AudioDevice>;

    fn open(&self, tuning: &CaptureTuning, level: InputLevel) -> AppResult<OpenedSystemAudio>;
}
