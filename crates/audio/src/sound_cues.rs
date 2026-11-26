//! Output audio device enumeration and bundled dictation sound cue playback via `cpal`.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{
    Data, Device, Error as DeviceError, ErrorKind as DeviceErrorKind, FromSample, Host, I24,
    InterfaceType, OutputCallbackInfo, SampleFormat, SizedSample, U24, default_host,
};
use dictation_api::SoundCuePlayer;
use dictation_types::{
    AppError, AppResult, AudioChunk, AudioDevice, DeviceId, MAX_SOUND_CUE_VOLUME, SoundCue,
    SoundCuePlayback,
};

use crate::microphone::device_id;
use crate::mute::format_error_chain;
use crate::wav::decode_wav_pcm16_mono;
use crate::{ResampleTuning, SoundCueTuning, resample_to_mono};

const START_CUE_WAV: &[u8] = include_bytes!("../assets/cues/start.wav");
const STOP_CUE_WAV: &[u8] = include_bytes!("../assets/cues/stop.wav");
const ERROR_CUE_WAV: &[u8] = include_bytes!("../assets/cues/error.wav");

struct BundledCues {
    start: AudioChunk,
    stop: AudioChunk,
    error: AudioChunk,
}

fn bundled_cues() -> AppResult<&'static BundledCues> {
    static CACHE: OnceLock<Result<BundledCues, String>> = OnceLock::new();
    let result = CACHE.get_or_init(|| {
        let start = decode_wav_pcm16_mono(START_CUE_WAV).map_err(|err| err.to_string())?;
        let stop = decode_wav_pcm16_mono(STOP_CUE_WAV).map_err(|err| err.to_string())?;
        let error = decode_wav_pcm16_mono(ERROR_CUE_WAV).map_err(|err| err.to_string())?;
        Ok(BundledCues { start, stop, error })
    });
    match result {
        Ok(cues) => Ok(cues),
        Err(message) => Err(AppError::internal(format!(
            "bundled sound cue WAV could not be decoded: {message}"
        ))),
    }
}

pub(crate) fn cue_chunk(cue: SoundCue) -> AppResult<&'static AudioChunk> {
    let cues = bundled_cues()?;
    Ok(match cue {
        SoundCue::Start => &cues.start,
        SoundCue::Stop => &cues.stop,
        SoundCue::Error => &cues.error,
    })
}

/// Maps a 0..=100 user percentage to an amplitude multiplier using a perceptual square curve.
pub(crate) fn volume_gain(volume_percent: u8) -> f32 {
    let clamped = volume_percent.min(MAX_SOUND_CUE_VOLUME);
    let normalized = f32::from(clamped) / f32::from(MAX_SOUND_CUE_VOLUME);
    normalized * normalized
}

/// Resamples a mono cue chunk to `target_sample_rate_hz`, applies `volume_percent`, and expands
/// mono frames across `target_channels` interleaved output channels.
pub(crate) fn prepare_output_frames(
    cue: &AudioChunk,
    target_sample_rate_hz: u32,
    target_channels: u16,
    volume_percent: u8,
    resampling: &ResampleTuning,
) -> AppResult<Vec<f32>> {
    if target_sample_rate_hz == 0 || target_channels == 0 {
        return Err(AppError::audio(
            "output audio device reported zero sample rate or zero channels",
        ));
    }
    let gain = volume_gain(volume_percent);
    if gain <= 0.0 || cue.samples.is_empty() {
        return Ok(Vec::new());
    }
    let mono = if cue.sample_rate_hz == target_sample_rate_hz {
        cue.samples.clone()
    } else {
        resample_to_mono(cue, target_sample_rate_hz, resampling)?.samples
    };
    let channels = usize::from(target_channels);
    let mut interleaved = Vec::with_capacity(mono.len() * channels);
    for sample in mono {
        let scaled = (sample * gain).clamp(-1.0, 1.0);
        for _ in 0..channels {
            interleaved.push(scaled);
        }
    }
    Ok(interleaved)
}

fn describe_output(device: &Device, default_id: Option<&str>) -> Option<AudioDevice> {
    let id = device_id(device)?;
    let format = device.default_output_config().ok()?;
    let description = device.description().ok();
    let name = description
        .as_ref()
        .map_or_else(|| id.clone(), |d| d.name().to_owned());
    let interface = description
        .as_ref()
        .map_or(InterfaceType::Unknown, |d| d.interface_type());
    Some(AudioDevice {
        is_default: default_id == Some(id.as_str()),
        id: DeviceId::new(id),
        name,
        is_bluetooth: interface == InterfaceType::Bluetooth,
        is_built_in: interface == InterfaceType::BuiltIn,
        sample_rate_hz: format.sample_rate(),
        channels: format.channels(),
    })
}

fn find_output_device(host: &Host, wanted: Option<&DeviceId>) -> AppResult<Device> {
    if let Some(wanted_id) = wanted {
        match host.output_devices() {
            Ok(devices) => {
                for device in devices {
                    if device_id(&device).map(DeviceId::new).as_ref() == Some(wanted_id) {
                        return Ok(device);
                    }
                }
                log::warn!(
                    target: "audio::cues",
                    "Selected output device '{wanted_id}' is not currently connected; falling back to system default output"
                );
            }
            Err(error) => {
                log::warn!(
                    target: "audio::cues",
                    "Could not enumerate output devices while looking up '{wanted_id}' ({}); falling back to system default output",
                    format_error_chain(&error)
                );
            }
        }
    }
    host.default_output_device()
        .ok_or_else(|| AppError::audio("no audio output device is available"))
}

struct PlaybackCompletion {
    finished: bool,
    stream_error: Option<String>,
}

struct PlaybackShared {
    samples: Vec<f32>,
    cursor: AtomicUsize,
    completion: Mutex<PlaybackCompletion>,
    done: Condvar,
}

/// Transient output glitches (such as an initial Xrun when waking Core Audio) do not stop
/// playback; only fatal stream/device failures abort the cue.
pub(crate) fn is_fatal_output_error(kind: DeviceErrorKind) -> bool {
    !matches!(
        kind,
        DeviceErrorKind::Xrun | DeviceErrorKind::DeviceChanged | DeviceErrorKind::RealtimeDenied
    )
}

type WriteOut = fn(&mut Data, &PlaybackShared);

fn writer_for(format: SampleFormat) -> Option<WriteOut> {
    fn typed<T>(data: &mut Data, shared: &PlaybackShared)
    where
        T: SizedSample + FromSample<f32>,
    {
        let Some(out) = data.as_slice_mut::<T>() else {
            return;
        };
        let total = shared.samples.len();
        let cursor = shared.cursor.load(Ordering::Relaxed);
        if cursor >= total {
            out.fill(T::EQUILIBRIUM);
            return;
        }
        let to_copy = out.len().min(total - cursor);
        for (dst, &src) in out[..to_copy]
            .iter_mut()
            .zip(&shared.samples[cursor..cursor + to_copy])
        {
            *dst = T::from_sample(src);
        }
        out[to_copy..].fill(T::EQUILIBRIUM);
        let next = cursor + to_copy;
        shared.cursor.store(next, Ordering::Relaxed);
        if next >= total {
            let mut completion = shared
                .completion
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if !completion.finished {
                completion.finished = true;
                shared.done.notify_all();
            }
        }
    }

    let writer: WriteOut = match format {
        SampleFormat::F32 => typed::<f32>,
        SampleFormat::F64 => typed::<f64>,
        SampleFormat::I8 => typed::<i8>,
        SampleFormat::I16 => typed::<i16>,
        SampleFormat::I24 => typed::<I24>,
        SampleFormat::I32 => typed::<i32>,
        SampleFormat::I64 => typed::<i64>,
        SampleFormat::U8 => typed::<u8>,
        SampleFormat::U16 => typed::<u16>,
        SampleFormat::U24 => typed::<U24>,
        SampleFormat::U32 => typed::<u32>,
        SampleFormat::U64 => typed::<u64>,
        _ => return None,
    };
    Some(writer)
}

/// Cross-platform sound cue player and output device lister backed by `cpal`.
#[derive(Debug, Clone)]
pub struct CpalSoundCuePlayer {
    resampling: ResampleTuning,
    tuning: SoundCueTuning,
}

impl CpalSoundCuePlayer {
    pub fn new(resampling: ResampleTuning, tuning: SoundCueTuning) -> AppResult<Self> {
        resampling.validate()?;
        tuning.validate()?;
        Ok(Self { resampling, tuning })
    }

    fn play_sync(&self, playback: &SoundCuePlayback, post_guard: bool) -> AppResult<()> {
        playback.validate()?;
        if playback.volume_percent == 0 {
            return Ok(());
        }
        let cue = cue_chunk(playback.cue)?;
        let host = default_host();
        let device = find_output_device(&host, playback.output_device_id.as_ref())?;
        let config = device.default_output_config().map_err(|error| {
            let chain = format_error_chain(&error);
            log::error!(
                target: "audio::cues",
                "Failed to read default output device format: {chain}"
            );
            AppError::audio(format!("failed to read output device format: {chain}"))
        })?;
        let sample_format = config.sample_format();
        let Some(write_out) = writer_for(sample_format) else {
            return Err(AppError::unsupported(format!(
                "output device sample format {sample_format} is not supported for sound cues"
            )));
        };
        let target_rate = config.sample_rate();
        let target_channels = config.channels();
        let samples = prepare_output_frames(
            cue,
            target_rate,
            target_channels,
            playback.volume_percent,
            &self.resampling,
        )?;
        if samples.is_empty() {
            return Ok(());
        }
        let expected_duration = Duration::from_millis(cue.duration_ms());
        let shared = Arc::new(PlaybackShared {
            samples,
            cursor: AtomicUsize::new(0),
            completion: Mutex::new(PlaybackCompletion {
                finished: false,
                stream_error: None,
            }),
            done: Condvar::new(),
        });
        let for_audio = Arc::clone(&shared);
        let for_error = Arc::clone(&shared);
        let stream = device
            .build_output_stream_raw(
                config.into(),
                sample_format,
                move |data: &mut Data, _: &OutputCallbackInfo| write_out(data, &for_audio),
                move |error: DeviceError| {
                    let chain = format_error_chain(&error);
                    if !is_fatal_output_error(error.kind()) {
                        log::debug!(
                            target: "audio::cues",
                            "Ignoring transient output stream glitch during sound cue playback: {chain}"
                        );
                        return;
                    }
                    log::warn!(
                        target: "audio::cues",
                        "Output stream reported a fatal error while playing sound cue: {chain}"
                    );
                    let mut completion = for_error
                        .completion
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    if completion.stream_error.is_none() {
                        completion.stream_error = Some(chain);
                    }
                    completion.finished = true;
                    for_error.done.notify_all();
                },
                Some(Duration::from_millis(self.tuning.stream_timeout_ms)),
            )
            .map_err(|error| {
                let chain = format_error_chain(&error);
                log::error!(
                    target: "audio::cues",
                    "Failed to open output stream for sound cue '{}': {chain}",
                    playback.cue
                );
                AppError::audio(format!("failed to open output stream: {chain}"))
            })?;
        stream.play().map_err(|error| {
            let chain = format_error_chain(&error);
            log::error!(
                target: "audio::cues",
                "Failed to start output stream for sound cue '{}': {chain}",
                playback.cue
            );
            AppError::audio(format!("failed to start output stream: {chain}"))
        })?;

        let deadline = Instant::now()
            + expected_duration
            + Duration::from_millis(self.tuning.stream_timeout_ms);
        let mut completion = shared
            .completion
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        while !completion.finished {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                log::warn!(
                    target: "audio::cues",
                    "Timed out waiting for sound cue '{}' output buffer to drain",
                    playback.cue
                );
                break;
            };
            let (guard, timeout) = shared
                .done
                .wait_timeout(completion, remaining)
                .unwrap_or_else(PoisonError::into_inner);
            completion = guard;
            if timeout.timed_out() {
                break;
            }
        }
        let stream_error = completion.stream_error.clone();
        drop(completion);

        thread::sleep(Duration::from_millis(self.tuning.drain_pad_ms));
        drop(stream);

        if post_guard && self.tuning.post_start_guard_ms > 0 {
            thread::sleep(Duration::from_millis(self.tuning.post_start_guard_ms));
        }

        if let Some(detail) = stream_error {
            return Err(AppError::audio(format!(
                "output stream error while playing sound cue '{}': {detail}",
                playback.cue
            )));
        }
        Ok(())
    }
}

impl SoundCuePlayer for CpalSoundCuePlayer {
    fn list_output_devices(&self) -> AppResult<Vec<AudioDevice>> {
        let host = default_host();
        let default_id = host.default_output_device().and_then(|d| device_id(&d));
        let devices = host.output_devices().map_err(|error| {
            let chain = format_error_chain(&error);
            log::error!(
                target: "audio::cues",
                "Failed to enumerate audio output devices: {chain}"
            );
            AppError::audio(format!("failed to list audio output devices: {chain}"))
        })?;
        Ok(devices
            .filter_map(|device| describe_output(&device, default_id.as_deref()))
            .collect())
    }

    fn play(&self, playback: &SoundCuePlayback, blocking: bool) -> AppResult<()> {
        playback.validate()?;
        if playback.volume_percent == 0 {
            return Ok(());
        }
        if blocking {
            return self.play_sync(playback, true);
        }
        let player = self.clone();
        let request = playback.clone();
        if let Err(error) = thread::Builder::new()
            .name("voicedeck-sound-cue".to_owned())
            .spawn(move || {
                if let Err(play_error) = player.play_sync(&request, false) {
                    log::warn!(
                        target: "audio::cues",
                        "Background playback of sound cue '{}' failed (kind={}): {}",
                        request.cue,
                        play_error.kind.code(),
                        format_error_chain(&play_error)
                    );
                }
            })
        {
            let chain = format_error_chain(&error);
            log::error!(
                target: "audio::cues",
                "Could not spawn background thread for sound cue '{}': {chain}",
                playback.cue
            );
            return Err(AppError::audio(format!(
                "could not play sound cue in background: {chain}"
            )));
        }
        Ok(())
    }
}

#[cfg(test)]
#[path = "sound_cues_tests.rs"]
mod tests;
