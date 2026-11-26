//! Minimal RIFF/WAVE 16-bit linear PCM decoder for bundled sound cue assets.

use dictation_types::{AppError, AppResult, AudioChunk};

use crate::downmix_to_mono;

pub(crate) const RIFF_HEADER_BYTES: usize = 12;
const CHUNK_HEADER_BYTES: usize = 8;
const FMT_MIN_BYTES: usize = 16;
pub(crate) const PCM_FORMAT_TAG: u16 = 1;
pub(crate) const PCM16_BITS_PER_SAMPLE: u16 = 16;
pub(crate) const PCM16_SAMPLE_BYTES: usize = 2;
pub(crate) const PCM16_SCALE: f32 = 32768.0;

pub(crate) fn read_u16_le(bytes: &[u8], offset: usize) -> Option<u16> {
    let array: [u8; 2] = bytes.get(offset..offset + 2)?.try_into().ok()?;
    Some(u16::from_le_bytes(array))
}

pub(crate) fn read_u32_le(bytes: &[u8], offset: usize) -> Option<u32> {
    let array: [u8; 4] = bytes.get(offset..offset + 4)?.try_into().ok()?;
    Some(u32::from_le_bytes(array))
}

/// Decodes a canonical or multi-chunk RIFF/WAVE 16-bit PCM byte stream into mono `f32` samples.
pub(crate) fn decode_wav_pcm16_mono(bytes: &[u8]) -> AppResult<AudioChunk> {
    if bytes.len() < RIFF_HEADER_BYTES {
        return Err(AppError::audio("WAV data is shorter than the RIFF header"));
    }
    if &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(AppError::audio("WAV data does not start with RIFF/WAVE"));
    }
    let mut offset = RIFF_HEADER_BYTES;
    let mut format: Option<(u16, u32, u16)> = None;
    let mut pcm_bytes: Option<&[u8]> = None;

    while offset + CHUNK_HEADER_BYTES <= bytes.len() {
        let tag = &bytes[offset..offset + 4];
        let size = read_u32_le(bytes, offset + 4)
            .ok_or_else(|| AppError::audio("truncated WAV chunk header"))?
            as usize;
        let body_start = offset + CHUNK_HEADER_BYTES;
        let body_end = body_start
            .checked_add(size)
            .ok_or_else(|| AppError::audio("WAV chunk size overflow"))?;
        let Some(body) = bytes.get(body_start..body_end) else {
            return Err(AppError::audio("WAV chunk extends past end of file"));
        };
        if tag == b"fmt " {
            if body.len() < FMT_MIN_BYTES {
                return Err(AppError::audio("WAV fmt chunk is truncated"));
            }
            let audio_format = read_u16_le(body, 0).unwrap_or(0);
            let channels = read_u16_le(body, 2).unwrap_or(0);
            let sample_rate = read_u32_le(body, 4).unwrap_or(0);
            let bits_per_sample = read_u16_le(body, 14).unwrap_or(0);
            if audio_format != PCM_FORMAT_TAG {
                return Err(AppError::unsupported(format!(
                    "WAV audio format {audio_format} is not linear PCM"
                )));
            }
            if bits_per_sample != PCM16_BITS_PER_SAMPLE {
                return Err(AppError::unsupported(format!(
                    "WAV bit depth {bits_per_sample} is not 16-bit PCM"
                )));
            }
            if channels == 0 || sample_rate == 0 {
                return Err(AppError::audio("WAV declares zero channels or sample rate"));
            }
            format = Some((channels, sample_rate, bits_per_sample));
        } else if tag == b"data" {
            pcm_bytes = Some(body);
        }
        offset = body_end + (size & 1);
    }

    let (channels, sample_rate_hz, _) =
        format.ok_or_else(|| AppError::audio("WAV is missing its fmt chunk"))?;
    let data = pcm_bytes.ok_or_else(|| AppError::audio("WAV is missing its data chunk"))?;
    let frame_bytes = usize::from(channels) * PCM16_SAMPLE_BYTES;
    if data.len() % frame_bytes != 0 {
        return Err(AppError::audio(
            "WAV data chunk does not align to whole sample frames",
        ));
    }
    let mut interleaved = Vec::with_capacity(data.len() / PCM16_SAMPLE_BYTES);
    for &pair in data.as_chunks::<PCM16_SAMPLE_BYTES>().0 {
        let sample = i16::from_le_bytes(pair);
        interleaved.push(f32::from(sample) / PCM16_SCALE);
    }
    let mono = if channels == 1 {
        interleaved
    } else {
        downmix_to_mono(&interleaved, channels)?
    };
    Ok(AudioChunk::new(mono, sample_rate_hz, 1))
}
