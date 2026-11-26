//! Decodes saved dictation recordings (WAV PCM16 and MP3) back into mono `f32` samples so
//! historical or failed recordings can be re-transcribed through any configured speech engine.

use std::io::Cursor;

use dictation_types::{AppError, AppResult, AudioChunk};
use symphonia::core::audio::GenericAudioBufferRef;
use symphonia::core::audio::conv::ConvertibleSample;
use symphonia::core::codecs::CodecParameters;
use symphonia::core::codecs::audio::{AudioDecoder, AudioDecoderOptions};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::{FormatOptions, FormatReader};
use symphonia::core::io::MediaSourceStream;
use symphonia::default::codecs::MpaDecoder;
use symphonia::default::formats::MpaReader;

use crate::downmix_to_mono;
use crate::wav::{RIFF_HEADER_BYTES, decode_wav_pcm16_mono};

const RIFF_TAG_BYTES: usize = 4;
const WAVE_TAG_OFFSET: usize = 8;

/// Decodes a WAV or MP3 recording byte buffer into mono `f32` samples at the recording's native
/// sample rate. Detects WAV via its `RIFF`/`WAVE` signature and falls back to MP3 decoding when
/// the extension or bytes indicate MPEG audio.
pub fn decode_audio(bytes: &[u8], extension: Option<&str>) -> AppResult<AudioChunk> {
    if bytes.is_empty() {
        return Err(AppError::audio("the recording file is empty"));
    }
    let normalized_ext =
        extension.map(|ext| ext.trim().trim_start_matches('.').to_ascii_lowercase());
    let looks_like_wav = bytes.len() >= RIFF_HEADER_BYTES
        && &bytes[..RIFF_TAG_BYTES] == b"RIFF"
        && &bytes[WAVE_TAG_OFFSET..RIFF_HEADER_BYTES] == b"WAVE";
    if looks_like_wav || normalized_ext.as_deref() == Some("wav") {
        return decode_wav_pcm16_mono(bytes);
    }
    if normalized_ext.as_deref() == Some("mp3") || normalized_ext.is_none() {
        return decode_mp3_mono(bytes);
    }
    Err(AppError::unsupported(format!(
        "unsupported recording format '{}'",
        normalized_ext.as_deref().unwrap_or("unknown")
    )))
}

fn decode_mp3_mono(bytes: &[u8]) -> AppResult<AudioChunk> {
    let source = Box::new(Cursor::new(bytes.to_vec()));
    let mss = MediaSourceStream::new(source, Default::default());
    let format_opts = FormatOptions::default();
    let mut reader = MpaReader::try_new(mss, format_opts)
        .map_err(|err| AppError::audio(format!("MP3 recording could not be opened: {err}")))?;

    let (track_id, audio_params) = reader
        .tracks()
        .iter()
        .find_map(|track| match track.codec_params.as_ref() {
            Some(CodecParameters::Audio(params)) => Some((track.id, params.clone())),
            _ => None,
        })
        .ok_or_else(|| AppError::audio("MP3 recording contains no audio track"))?;

    let mut decoder_opts = AudioDecoderOptions::default();
    decoder_opts.gapless = true;
    let mut decoder = MpaDecoder::try_new(&audio_params, &decoder_opts)
        .map_err(|err| AppError::audio(format!("MP3 decoder could not be initialized: {err}")))?;

    let mut sample_rate_hz = audio_params.sample_rate.unwrap_or(0);
    let mut mono = Vec::new();
    let mut interleaved = Vec::new();

    loop {
        let packet = match reader.next_packet() {
            Ok(Some(packet)) => packet,
            Ok(None) => break,
            Err(SymphoniaError::IoError(err))
                if err.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                break;
            }
            Err(err) => {
                return Err(AppError::audio(format!(
                    "MP3 recording could not be read: {err}"
                )));
            }
        };
        if packet.track_id != track_id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(decoded) => decoded,
            Err(SymphoniaError::DecodeError(_)) => continue,
            Err(err) => {
                return Err(AppError::audio(format!(
                    "MP3 recording could not be decoded: {err}"
                )));
            }
        };
        let spec = decoded.spec();
        if spec.rate() > 0 {
            sample_rate_hz = spec.rate();
        }
        let channels = u16::try_from(spec.channels().count())
            .map_err(|_| AppError::audio("MP3 recording has too many audio channels"))?;
        if channels == 0 || decoded.frames() == 0 {
            continue;
        }
        interleaved.clear();
        copy_buffer_to_f32(&decoded, &mut interleaved);
        if channels == 1 {
            mono.extend_from_slice(&interleaved);
        } else {
            mono.extend(downmix_to_mono(&interleaved, channels)?);
        }
    }

    if sample_rate_hz == 0 || mono.is_empty() {
        return Err(AppError::audio(
            "MP3 recording contained no decodable audio",
        ));
    }
    Ok(AudioChunk::new(mono, sample_rate_hz, 1))
}

fn copy_buffer_to_f32(buffer: &GenericAudioBufferRef<'_>, out: &mut Vec<f32>)
where
    f32: ConvertibleSample,
{
    buffer.copy_to_vec_interleaved(out);
}
