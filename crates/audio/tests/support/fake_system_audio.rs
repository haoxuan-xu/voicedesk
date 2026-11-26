#![allow(dead_code)]

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use audio::system_audio_tap::{
    OpenedSystemAudio, SYSTEM_AUDIO_DEVICE_ID, SYSTEM_AUDIO_DEVICE_NAME, SystemAudioBackend,
    SystemAudioDelivery, SystemAudioStream, TapTrouble,
};
use audio::{CaptureTuning, ResampleTuning, SystemAudioSession, SystemAudioSource};
use dictation_api::AudioCaptureSession;
use dictation_types::{AppError, AppResult, AudioCaptureConfig, AudioDevice, DeviceId, InputLevel};

pub const PATIENCE_MS: u64 = 200;
pub const REOPEN_MS: u64 = 30;
pub const READ_MS: u64 = 80;

pub fn capture() -> CaptureTuning {
    CaptureTuning {
        stream_timeout_ms: PATIENCE_MS,
        no_signal_timeout_ms: PATIENCE_MS,
        device_switch_poll_ms: 2,
        reopen_interval_ms: REOPEN_MS,
        level_window_ms: 10,
        max_recording_ms: 60_000,
    }
}

pub fn resampling() -> ResampleTuning {
    ResampleTuning {
        block_frames: 256,
        min_sample_rate_hz: 8_000,
        max_sample_rate_hz: 96_000,
    }
}

struct FakeStreamHandle {
    paused: Arc<AtomicBool>,
    drops: Arc<AtomicUsize>,
    _alive: Arc<()>,
}

impl SystemAudioStream for FakeStreamHandle {
    fn pause(&self) {
        self.paused.store(true, Ordering::Release);
    }
}

impl Drop for FakeStreamHandle {
    fn drop(&mut self) {
        self.drops.fetch_add(1, Ordering::AcqRel);
    }
}

struct OpenedRecord {
    delivery: Arc<SystemAudioDelivery>,
    paused: Arc<AtomicBool>,
    alive: Weak<()>,
}

struct Script {
    sample_rate_hz: u32,
    channels: u16,
    unsupported: bool,
    failing_opens: usize,
    next_open_error: Option<AppError>,
    exclusive: bool,
    trouble_on_open: Option<TapTrouble>,
    open_calls: usize,
    drops: Arc<AtomicUsize>,
    opened: Vec<OpenedRecord>,
}

impl Default for Script {
    fn default() -> Self {
        Self {
            sample_rate_hz: 48_000,
            channels: 2,
            unsupported: false,
            failing_opens: 0,
            next_open_error: None,
            exclusive: false,
            trouble_on_open: None,
            open_calls: 0,
            drops: Arc::new(AtomicUsize::new(0)),
            opened: Vec::new(),
        }
    }
}

#[derive(Clone, Default)]
pub struct FakeSystemAudio(Arc<Mutex<Script>>);

impl FakeSystemAudio {
    pub fn with_format(sample_rate_hz: u32, channels: u16) -> Self {
        let fake = Self::default();
        fake.set_format(sample_rate_hz, channels);
        fake
    }

    pub fn unsupported() -> Self {
        let fake = Self::default();
        fake.script().unsupported = true;
        fake
    }

    fn script(&self) -> MutexGuard<'_, Script> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn set_format(&self, sample_rate_hz: u32, channels: u16) {
        let mut script = self.script();
        script.sample_rate_hz = sample_rate_hz;
        script.channels = channels;
    }

    pub fn fail_next_opens(&self, count: usize) {
        self.script().failing_opens = count;
    }

    pub fn fail_with(&self, error: AppError) {
        self.script().next_open_error = Some(error);
    }

    pub fn make_exclusive(&self) {
        self.script().exclusive = true;
    }

    pub fn trouble_on_open(&self, trouble: TapTrouble) {
        self.script().trouble_on_open = Some(trouble);
    }

    pub fn open_calls(&self) -> usize {
        self.script().open_calls
    }

    pub fn opened_count(&self) -> usize {
        self.script().opened.len()
    }

    pub fn dropped_count(&self) -> usize {
        self.script().drops.load(Ordering::Acquire)
    }

    pub fn last_paused(&self) -> bool {
        self.script()
            .opened
            .last()
            .is_some_and(|rec| rec.paused.load(Ordering::Acquire))
    }

    pub fn current(&self) -> Arc<SystemAudioDelivery> {
        Arc::clone(
            &self
                .script()
                .opened
                .last()
                .expect("a system audio stream was opened")
                .delivery,
        )
    }

    pub fn deliver(&self, samples: &[f32]) {
        self.current().push(samples.iter().copied());
    }

    pub fn report(&self, trouble: TapTrouble, message: &str) {
        self.current().report(trouble, message);
    }

    pub fn report_error(&self, trouble: TapTrouble, error: AppError) {
        self.current().report_error(trouble, error);
    }

    pub fn source(&self) -> SystemAudioSource {
        SystemAudioSource::with_backend(Arc::new(self.clone()), resampling(), capture())
            .expect("valid tuning")
    }

    pub fn start_session(&self, config: &AudioCaptureConfig) -> SystemAudioSession {
        SystemAudioSession::start(Arc::new(self.clone()), capture(), &resampling(), config)
            .expect("system audio session starts")
    }
}

impl SystemAudioBackend for FakeSystemAudio {
    fn describe_device(&self) -> AppResult<AudioDevice> {
        let script = self.script();
        if script.unsupported {
            return Err(AppError::unsupported(
                "system audio capture is not supported on this OS",
            ));
        }
        Ok(AudioDevice {
            id: DeviceId::new(SYSTEM_AUDIO_DEVICE_ID),
            name: SYSTEM_AUDIO_DEVICE_NAME.to_owned(),
            is_default: true,
            is_bluetooth: false,
            is_built_in: false,
            sample_rate_hz: script.sample_rate_hz,
            channels: script.channels,
        })
    }

    fn open(&self, tuning: &CaptureTuning, level: InputLevel) -> AppResult<OpenedSystemAudio> {
        let mut script = self.script();
        script.open_calls += 1;
        if script.unsupported {
            return Err(AppError::unsupported(
                "system audio capture is not supported on this OS",
            ));
        }
        if let Some(error) = script.next_open_error.take() {
            return Err(error);
        }
        if script.failing_opens > 0 {
            script.failing_opens -= 1;
            return Err(AppError::audio("system audio tap is temporarily busy"));
        }
        if script.exclusive && script.opened.iter().any(|rec| rec.alive.strong_count() > 0) {
            return Err(AppError::audio("previous tap stream is still open"));
        }

        let rate = script.sample_rate_hz;
        let channels = script.channels;
        let delivery = SystemAudioDelivery::new(rate, channels, tuning, level)?;
        let paused = Arc::new(AtomicBool::new(false));
        let alive = Arc::new(());
        let handle = FakeStreamHandle {
            paused: Arc::clone(&paused),
            drops: Arc::clone(&script.drops),
            _alive: Arc::clone(&alive),
        };
        script.opened.push(OpenedRecord {
            delivery: Arc::clone(&delivery),
            paused,
            alive: Arc::downgrade(&alive),
        });
        if let Some(trouble) = script.trouble_on_open {
            delivery.report(trouble, "stopped on open");
        }
        Ok(OpenedSystemAudio {
            stream: Box::new(handle),
            delivery,
            sample_rate_hz: rate,
            channels,
        })
    }
}

pub fn read(session: &mut dyn AudioCaptureSession) -> Option<Vec<f32>> {
    session
        .read_chunk(Duration::from_millis(READ_MS))
        .expect("reading works")
        .map(|chunk| chunk.samples)
}
