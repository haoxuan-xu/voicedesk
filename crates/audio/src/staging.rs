//! Streams captured audio into an incremental PCM16 WAVE staging file during recording so an
//! unexpected crash or forced termination still leaves recoverable audio on disk.

use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use dictation_types::{AppError, AppResult, AudioChunk};

use crate::downmix_to_mono;
use crate::wav::{
    PCM_FORMAT_TAG, PCM16_BITS_PER_SAMPLE, PCM16_SAMPLE_BYTES, PCM16_SCALE, RIFF_HEADER_BYTES,
    read_u16_le, read_u32_le,
};

/// Filename prefix identifying an in-progress crash-recovery recording file.
pub const STAGING_PREFIX: &str = "in-progress-";
/// Filename suffix identifying an in-progress crash-recovery recording file.
pub const STAGING_SUFFIX: &str = ".wav.part";

const WAV_HEADER_BYTES: usize = 44;
const WAV_RIFF_AFTER_SIZE_BYTES: u32 = 36;
const WAV_FMT_CHUNK_BYTES: u32 = 16;
const RIFF_TAG_BYTES: usize = 4;
const WAVE_TAG_OFFSET: usize = 8;
const FMT_TAG_OFFSET: usize = 12;
const FMT_FORMAT_OFFSET: usize = 20;
const FMT_CHANNELS_OFFSET: usize = 22;
const FMT_SAMPLE_RATE_OFFSET: usize = 24;
const FMT_BITS_OFFSET: usize = 34;
const DATA_TAG_OFFSET: usize = 36;

/// Appends captured `f32` audio chunks as 16-bit PCM into a staging `.wav.part` file on disk.
pub struct AudioStager {
    path: PathBuf,
    writer: BufWriter<File>,
    sample_rate_hz: u32,
    channels: u16,
    samples_since_flush: usize,
    written_samples: usize,
}

impl AudioStager {
    /// Creates `path` (and its parent folder) with a canonical 44-byte PCM16 WAVE header so the
    /// sample rate and channel count are durable immediately even before the first speech arrives.
    pub fn create(path: PathBuf, sample_rate_hz: u32, channels: u16) -> AppResult<Self> {
        if sample_rate_hz == 0 || channels == 0 {
            return Err(AppError::validation(
                "audio staging requires non-zero sample rate and channel count",
            ));
        }
        let header = build_pcm16_header(sample_rate_hz, channels, 0)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|err| {
                AppError::storage(format!("the folder for recordings cannot be made: {err}"))
            })?;
        }
        let file = File::create(&path).map_err(|err| {
            AppError::storage(format!("the staging recording could not be created: {err}"))
        })?;
        let mut writer = BufWriter::new(file);
        if let Err(err) = writer.write_all(&header).and_then(|()| writer.flush()) {
            drop(writer);
            let _ = fs::remove_file(&path);
            return Err(AppError::storage(format!(
                "the staging header could not be written: {err}"
            )));
        }
        Ok(Self {
            path,
            writer,
            sample_rate_hz,
            channels,
            samples_since_flush: 0,
            written_samples: 0,
        })
    }

    /// Encodes `samples` as little-endian PCM16 and appends them to the staging file, flushing
    /// roughly once per second of audio to bound crash loss without per-frame disk sync overhead.
    pub fn append(&mut self, samples: &[f32]) -> AppResult<()> {
        if samples.is_empty() {
            return Ok(());
        }
        let scale = f32::from(i16::MAX);
        for &sample in samples {
            let clamped = if sample.is_finite() {
                sample.clamp(-1.0, 1.0)
            } else {
                0.0
            };
            let pcm = (clamped * scale).round() as i16;
            self.writer.write_all(&pcm.to_le_bytes()).map_err(|err| {
                AppError::storage(format!("the staging recording could not be written: {err}"))
            })?;
        }
        self.written_samples = self.written_samples.saturating_add(samples.len());
        self.samples_since_flush = self.samples_since_flush.saturating_add(samples.len());
        let flush_threshold =
            (self.sample_rate_hz as usize).saturating_mul(usize::from(self.channels));
        if self.samples_since_flush >= flush_threshold {
            self.writer.flush().map_err(|err| {
                AppError::storage(format!("the staging recording could not be flushed: {err}"))
            })?;
            self.samples_since_flush = 0;
        }
        Ok(())
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Flushes and closes the staging file without deleting it (caller manages final cleanup).
    pub fn close(mut self) -> AppResult<PathBuf> {
        self.writer.flush().map_err(|err| {
            AppError::storage(format!("the staging recording could not be flushed: {err}"))
        })?;
        Ok(self.path)
    }

    /// Closes and removes the staging file (used after cancellation or once finalized elsewhere).
    pub fn discard(mut self) {
        let _ = self.writer.flush();
        drop(self.writer);
        let _ = fs::remove_file(&self.path);
    }
}

/// Reads an interrupted `.wav.part` file whose RIFF/data sizes were never patched on exit and
/// recovers all complete PCM16 audio frames as a mono `AudioChunk`. Returns `Ok(None)` when the
/// file carries only a header and zero complete audio frames.
pub fn recover_staged_wav(path: &Path) -> AppResult<Option<AudioChunk>> {
    let bytes = fs::read(path).map_err(|err| {
        AppError::storage(format!(
            "the interrupted recording could not be read: {err}"
        ))
    })?;
    recover_staged_wav_bytes(&bytes)
}

/// Pure byte-level recovery helper for interrupted `.wav.part` staging files.
pub fn recover_staged_wav_bytes(bytes: &[u8]) -> AppResult<Option<AudioChunk>> {
    if bytes.len() < WAV_HEADER_BYTES {
        return Ok(None);
    }
    if &bytes[..RIFF_TAG_BYTES] != b"RIFF"
        || &bytes[WAVE_TAG_OFFSET..RIFF_HEADER_BYTES] != b"WAVE"
        || &bytes[FMT_TAG_OFFSET..FMT_TAG_OFFSET + RIFF_TAG_BYTES] != b"fmt "
        || &bytes[DATA_TAG_OFFSET..DATA_TAG_OFFSET + RIFF_TAG_BYTES] != b"data"
    {
        return Err(AppError::audio(
            "interrupted recording header is not a valid PCM WAVE staging file",
        ));
    }
    let audio_format = read_u16_le(bytes, FMT_FORMAT_OFFSET).unwrap_or(0);
    let channels = read_u16_le(bytes, FMT_CHANNELS_OFFSET).unwrap_or(0);
    let sample_rate_hz = read_u32_le(bytes, FMT_SAMPLE_RATE_OFFSET).unwrap_or(0);
    let bits_per_sample = read_u16_le(bytes, FMT_BITS_OFFSET).unwrap_or(0);
    if audio_format != PCM_FORMAT_TAG
        || bits_per_sample != PCM16_BITS_PER_SAMPLE
        || channels == 0
        || sample_rate_hz == 0
    {
        return Err(AppError::audio(
            "interrupted recording declares an unsupported PCM WAVE format",
        ));
    }
    let raw_data = &bytes[WAV_HEADER_BYTES..];
    let frame_bytes = usize::from(channels) * PCM16_SAMPLE_BYTES;
    let usable_bytes = raw_data.len() - (raw_data.len() % frame_bytes);
    if usable_bytes == 0 {
        return Ok(None);
    }
    let data = &raw_data[..usable_bytes];
    let mut interleaved = Vec::with_capacity(data.len() / PCM16_SAMPLE_BYTES);
    for &pair in data.as_chunks::<PCM16_SAMPLE_BYTES>().0 {
        interleaved.push(f32::from(i16::from_le_bytes(pair)) / PCM16_SCALE);
    }
    let mono = if channels == 1 {
        interleaved
    } else {
        downmix_to_mono(&interleaved, channels)?
    };
    Ok(Some(AudioChunk::new(mono, sample_rate_hz, 1)))
}

fn build_pcm16_header(sample_rate_hz: u32, channels: u16, data_bytes: u32) -> AppResult<Vec<u8>> {
    let riff_size = WAV_RIFF_AFTER_SIZE_BYTES
        .checked_add(data_bytes)
        .ok_or_else(|| AppError::validation("audio recording exceeds the WAVE size limit"))?;
    let block_align = channels
        .checked_mul(PCM16_SAMPLE_BYTES as u16)
        .ok_or_else(|| AppError::validation("audio channel count exceeds the WAVE limit"))?;
    let byte_rate = sample_rate_hz
        .checked_mul(u32::from(block_align))
        .ok_or_else(|| AppError::validation("audio byte rate exceeds the WAVE limit"))?;

    let mut header = Vec::with_capacity(WAV_HEADER_BYTES);
    header.extend_from_slice(b"RIFF");
    header.extend_from_slice(&riff_size.to_le_bytes());
    header.extend_from_slice(b"WAVE");
    header.extend_from_slice(b"fmt ");
    header.extend_from_slice(&WAV_FMT_CHUNK_BYTES.to_le_bytes());
    header.extend_from_slice(&PCM_FORMAT_TAG.to_le_bytes());
    header.extend_from_slice(&channels.to_le_bytes());
    header.extend_from_slice(&sample_rate_hz.to_le_bytes());
    header.extend_from_slice(&byte_rate.to_le_bytes());
    header.extend_from_slice(&block_align.to_le_bytes());
    header.extend_from_slice(&PCM16_BITS_PER_SAMPLE.to_le_bytes());
    header.extend_from_slice(b"data");
    header.extend_from_slice(&data_bytes.to_le_bytes());
    Ok(header)
}

#[cfg(test)]
#[path = "staging_tests.rs"]
mod tests;
