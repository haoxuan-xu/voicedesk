use crate::model_facts::AudioEncoding;

/// Encodes mono floating-point samples in `[-1.0, 1.0]` into raw PCM bytes.
pub(crate) fn encode_samples(samples: &[f32], encoding: AudioEncoding) -> Vec<u8> {
    let mut out = Vec::with_capacity(samples.len().saturating_mul(encoding.bytes_per_sample()));
    match encoding {
        AudioEncoding::PcmS16Le => {
            for &sample in samples {
                out.extend_from_slice(&float_to_i16(sample).to_le_bytes());
            }
        }
        AudioEncoding::PcmS16Be => {
            for &sample in samples {
                out.extend_from_slice(&float_to_i16(sample).to_be_bytes());
            }
        }
        AudioEncoding::PcmF32Le => {
            for &sample in samples {
                out.extend_from_slice(&finite_clamped(sample).to_le_bytes());
            }
        }
        AudioEncoding::PcmF32Be => {
            for &sample in samples {
                out.extend_from_slice(&finite_clamped(sample).to_be_bytes());
            }
        }
    }
    out
}

/// Zero-valued raw PCM bytes covering `duration_ms` at `sample_rate_hz`.
pub(crate) fn silence_bytes(
    sample_rate_hz: u32,
    duration_ms: u64,
    encoding: AudioEncoding,
) -> Vec<u8> {
    let samples = u64::from(sample_rate_hz).saturating_mul(duration_ms) / 1_000;
    let byte_count = usize::try_from(samples)
        .unwrap_or(usize::MAX)
        .saturating_mul(encoding.bytes_per_sample());
    vec![0u8; byte_count]
}

/// Byte size of one outbound audio frame, aligned to whole samples and at least one sample.
pub(crate) fn chunk_size_bytes(
    sample_rate_hz: u32,
    chunk_ms: u64,
    encoding: AudioEncoding,
) -> usize {
    let samples = (u64::from(sample_rate_hz).saturating_mul(chunk_ms) / 1_000).max(1);
    usize::try_from(samples)
        .unwrap_or(1)
        .saturating_mul(encoding.bytes_per_sample())
}

pub(crate) fn samples_duration_ms(samples: usize, sample_rate_hz: u32) -> u64 {
    (samples as u64).saturating_mul(1_000) / u64::from(sample_rate_hz)
}

/// Converts a non-negative duration in seconds to rounded milliseconds.
pub(crate) fn seconds_to_ms(seconds: f64) -> u64 {
    if !seconds.is_finite() || seconds <= 0.0 {
        return 0;
    }
    let ms = (seconds * f64::from(1_000u16)).round();
    if ms >= u64::MAX as f64 {
        u64::MAX
    } else {
        ms as u64
    }
}

fn finite_clamped(sample: f32) -> f32 {
    if sample.is_finite() {
        sample.clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

fn float_to_i16(sample: f32) -> i16 {
    let clamped = finite_clamped(sample);
    if clamped >= 0.0 {
        (clamped * f32::from(i16::MAX)).round() as i16
    } else {
        (clamped * -f32::from(i16::MIN)).round() as i16
    }
}
