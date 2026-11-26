use dictation_types::{AppError, AppResult, AudioChunk, AudioFormat};
use mp3lame_encoder::{
    Bitrate, Builder, FlushGap, InterleavedPcm, Mode, MonoPcm, Quality, VbrMode,
};

use crate::EncodingTuning;

const WAV_HEADER_BYTES: usize = 44;
const WAV_RIFF_HEADER_AFTER_SIZE_BYTES: u32 = 36;
const WAV_PCM_FMT_CHUNK_BYTES: u32 = 16;
const WAV_PCM_FORMAT_TAG: u16 = 1;
const PCM16_BITS_PER_SAMPLE: u16 = 16;
const PCM16_BYTES_PER_SAMPLE: usize = 2;
const MP3_MAX_CHANNELS: u16 = 2;

const MP3_BITRATES: &[Bitrate] = &[
    Bitrate::Kbps8,
    Bitrate::Kbps16,
    Bitrate::Kbps24,
    Bitrate::Kbps32,
    Bitrate::Kbps40,
    Bitrate::Kbps48,
    Bitrate::Kbps64,
    Bitrate::Kbps80,
    Bitrate::Kbps96,
    Bitrate::Kbps112,
    Bitrate::Kbps128,
    Bitrate::Kbps160,
    Bitrate::Kbps192,
    Bitrate::Kbps224,
    Bitrate::Kbps256,
    Bitrate::Kbps320,
];

/// Encodes `chunk` in the caller-selected `format` using the configured encoding parameters.
pub fn encode_audio(
    chunk: &AudioChunk,
    format: AudioFormat,
    encoding: &EncodingTuning,
) -> AppResult<Vec<u8>> {
    if chunk.sample_rate_hz == 0 {
        return Err(AppError::validation(
            "audio sample rate must be greater than zero",
        ));
    }
    if chunk.channels == 0 {
        return Err(AppError::validation(
            "audio channel count must be greater than zero",
        ));
    }
    if !chunk
        .samples
        .len()
        .is_multiple_of(usize::from(chunk.channels))
    {
        return Err(AppError::validation(
            "audio sample count must be a multiple of the channel count",
        ));
    }
    match format {
        AudioFormat::WavPcm16 => encode_wav_pcm16(chunk),
        AudioFormat::Mp3 => encode_mp3(chunk, encoding),
    }
}

fn sanitize_sample(sample: f32) -> f32 {
    if sample.is_finite() {
        sample.clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

fn nearest_mp3_bitrate(kbps: u32) -> Bitrate {
    MP3_BITRATES
        .iter()
        .copied()
        .min_by_key(|&candidate| u32::from(candidate as u16).abs_diff(kbps))
        .unwrap_or(Bitrate::Kbps64)
}

fn encode_mp3(chunk: &AudioChunk, encoding: &EncodingTuning) -> AppResult<Vec<u8>> {
    encoding.validate()?;
    if chunk.channels > MP3_MAX_CHANNELS {
        return Err(AppError::validation(format!(
            "MP3 encoding supports at most {MP3_MAX_CHANNELS} channels, got {}",
            chunk.channels
        )));
    }
    if chunk.samples.is_empty() {
        return Err(AppError::validation(
            "MP3 recording must contain at least one audio sample",
        ));
    }

    let channel_mode = if chunk.channels == 1 {
        Mode::Mono
    } else {
        Mode::JointStereo
    };
    let mut encoder = Builder::new()
        .ok_or_else(|| AppError::audio("MP3 encoder could not be initialized"))?
        .with_num_channels(chunk.channels as u8)
        .map_err(|err| AppError::validation(format!("invalid MP3 channel count: {err}")))?
        .with_sample_rate(chunk.sample_rate_hz)
        .map_err(|err| AppError::validation(format!("invalid MP3 sample rate: {err}")))?
        .with_mode(channel_mode)
        .map_err(|err| AppError::validation(format!("invalid MP3 channel mode: {err}")))?
        .with_brate(nearest_mp3_bitrate(encoding.mp3_bitrate_kbps))
        .map_err(|err| AppError::validation(format!("invalid MP3 bitrate: {err}")))?
        .with_vbr_mode(VbrMode::Off)
        .map_err(|err| AppError::audio(format!("invalid MP3 rate mode: {err}")))?
        .with_quality(Quality::NearBest)
        .map_err(|err| AppError::audio(format!("invalid MP3 quality setting: {err}")))?
        .with_to_write_vbr_tag(true)
        .map_err(|err| AppError::audio(format!("could not enable MP3 info header: {err}")))?
        .build()
        .map_err(|err| AppError::validation(format!("MP3 encoder rejected parameters: {err}")))?;

    let sanitized: Vec<f32> = chunk.samples.iter().copied().map(sanitize_sample).collect();
    let frames = sanitized.len() / usize::from(chunk.channels);
    let mut encoded = Vec::with_capacity(mp3lame_encoder::max_required_buffer_size(frames));
    if chunk.channels == 1 {
        encoder
            .encode_to_vec(MonoPcm(&sanitized), &mut encoded)
            .map_err(|err| AppError::audio(format!("MP3 encoding failed: {err}")))?;
    } else {
        encoder
            .encode_to_vec(InterleavedPcm(&sanitized), &mut encoded)
            .map_err(|err| AppError::audio(format!("MP3 encoding failed: {err}")))?;
    }
    encoded.reserve(mp3lame_encoder::max_required_buffer_size(0));
    encoder
        .flush_to_vec::<FlushGap>(&mut encoded)
        .map_err(|err| AppError::audio(format!("MP3 flush failed: {err}")))?;

    let tag_size = encoder.lame_tag_size();
    let mut bytes = if tag_size > 0 {
        let mut tag = Vec::with_capacity(tag_size);
        let written = encoder.lame_tag_encode_to_vec(&mut tag);
        if written.is_some() && !tag.is_empty() {
            if encoded.len() >= tag.len() {
                encoded[..tag.len()].copy_from_slice(&tag);
                encoded
            } else {
                tag.extend_from_slice(&encoded);
                tag
            }
        } else {
            encoded
        }
    } else {
        encoded
    };

    if bytes.is_empty() {
        return Err(AppError::audio("MP3 encoder produced no audio frames"));
    }
    bytes.shrink_to_fit();
    Ok(bytes)
}

fn encode_wav_pcm16(chunk: &AudioChunk) -> AppResult<Vec<u8>> {
    let data_bytes = chunk
        .samples
        .len()
        .checked_mul(PCM16_BYTES_PER_SAMPLE)
        .and_then(|len| u32::try_from(len).ok())
        .ok_or_else(|| AppError::validation("audio recording exceeds the WAVE size limit"))?;
    let riff_size = WAV_RIFF_HEADER_AFTER_SIZE_BYTES
        .checked_add(data_bytes)
        .ok_or_else(|| AppError::validation("audio recording exceeds the WAVE size limit"))?;
    let block_align = chunk
        .channels
        .checked_mul(PCM16_BYTES_PER_SAMPLE as u16)
        .ok_or_else(|| AppError::validation("audio channel count exceeds the WAVE limit"))?;
    let byte_rate = chunk
        .sample_rate_hz
        .checked_mul(u32::from(block_align))
        .ok_or_else(|| AppError::validation("audio byte rate exceeds the WAVE limit"))?;

    let mut bytes = Vec::with_capacity(WAV_HEADER_BYTES + data_bytes as usize);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&riff_size.to_le_bytes());
    bytes.extend_from_slice(b"WAVE");
    bytes.extend_from_slice(b"fmt ");
    bytes.extend_from_slice(&WAV_PCM_FMT_CHUNK_BYTES.to_le_bytes());
    bytes.extend_from_slice(&WAV_PCM_FORMAT_TAG.to_le_bytes());
    bytes.extend_from_slice(&chunk.channels.to_le_bytes());
    bytes.extend_from_slice(&chunk.sample_rate_hz.to_le_bytes());
    bytes.extend_from_slice(&byte_rate.to_le_bytes());
    bytes.extend_from_slice(&block_align.to_le_bytes());
    bytes.extend_from_slice(&PCM16_BITS_PER_SAMPLE.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_bytes.to_le_bytes());

    let scale = f32::from(i16::MAX);
    for &sample in &chunk.samples {
        let pcm = (sanitize_sample(sample) * scale).round() as i16;
        bytes.extend_from_slice(&pcm.to_le_bytes());
    }
    Ok(bytes)
}
