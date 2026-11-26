use std::f32::consts::TAU;

use audio::{AudioConfig, EncodingTuning, encode_audio};
use dictation_types::{AudioChunk, AudioFormat, ErrorKind};

fn default_encoding() -> EncodingTuning {
    AudioConfig::bundled().expect("bundled config").encoding
}

fn sine_chunk(sample_rate_hz: u32, channels: u16, duration_secs: f32, freq_hz: f32) -> AudioChunk {
    let frames = (sample_rate_hz as f32 * duration_secs) as usize;
    let mut samples = Vec::with_capacity(frames * usize::from(channels));
    for frame in 0..frames {
        let t = frame as f32 / sample_rate_hz as f32;
        let value = 0.5 * (TAU * freq_hz * t).sin();
        for _ in 0..channels {
            samples.push(value);
        }
    }
    AudioChunk::new(samples, sample_rate_hz, channels)
}

#[test]
fn wav_pcm16_encodes_canonical_header_and_samples() {
    let encoding = default_encoding();
    let chunk = AudioChunk::new(
        vec![
            0.0,
            1.0,
            -1.0,
            0.5,
            -0.5,
            2.0,
            -3.0,
            f32::NAN,
            f32::INFINITY,
        ],
        16_000,
        1,
    );
    let bytes = encode_audio(&chunk, AudioFormat::WavPcm16, &encoding).expect("valid wav");

    assert_eq!(&bytes[0..4], b"RIFF");
    let data_bytes = (chunk.samples.len() * 2) as u32;
    assert_eq!(
        u32::from_le_bytes(bytes[4..8].try_into().unwrap()),
        36 + data_bytes
    );
    assert_eq!(&bytes[8..12], b"WAVE");
    assert_eq!(&bytes[12..16], b"fmt ");
    assert_eq!(u32::from_le_bytes(bytes[16..20].try_into().unwrap()), 16);
    assert_eq!(u16::from_le_bytes(bytes[20..22].try_into().unwrap()), 1);
    assert_eq!(u16::from_le_bytes(bytes[22..24].try_into().unwrap()), 1);
    assert_eq!(
        u32::from_le_bytes(bytes[24..28].try_into().unwrap()),
        16_000
    );
    assert_eq!(
        u32::from_le_bytes(bytes[28..32].try_into().unwrap()),
        32_000
    );
    assert_eq!(u16::from_le_bytes(bytes[32..34].try_into().unwrap()), 2);
    assert_eq!(u16::from_le_bytes(bytes[34..36].try_into().unwrap()), 16);
    assert_eq!(&bytes[36..40], b"data");
    assert_eq!(
        u32::from_le_bytes(bytes[40..44].try_into().unwrap()),
        data_bytes
    );
    assert_eq!(bytes.len(), 44 + data_bytes as usize);

    let decoded: Vec<i16> = bytes[44..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&pair| i16::from_le_bytes(pair))
        .collect();
    assert_eq!(
        decoded,
        vec![
            0,
            i16::MAX,
            -i16::MAX,
            16_384,
            -16_384,
            i16::MAX,
            -i16::MAX,
            0,
            0
        ]
    );
}

#[test]
fn wav_pcm16_rejects_unusable_audio_metadata() {
    let encoding = default_encoding();
    for chunk in [
        AudioChunk::new(vec![0.0; 4], 0, 1),
        AudioChunk::new(vec![0.0; 4], 16_000, 0),
        AudioChunk::new(vec![0.0; 3], 16_000, 2),
    ] {
        let err = encode_audio(&chunk, AudioFormat::WavPcm16, &encoding).expect_err("must reject");
        assert_eq!(err.kind, ErrorKind::Validation);
    }
}

struct ParsedMp3Summary {
    frame_count: usize,
    sample_rate_hz: u32,
    channels: u16,
    has_info_tag: bool,
    info_tag_frames: usize,
}

/// Walks every MPEG Audio Layer III frame from byte 0 to EOF, verifying frame sync, layer,
/// sample rate, channel mode, and frame-size alignment.
fn parse_mp3_frames(bytes: &[u8]) -> ParsedMp3Summary {
    let mut offset = 0usize;
    let mut frame_count = 0usize;
    let mut sample_rate_hz = 0u32;
    let mut channels = 0u16;
    let mut info_tag_frames = 0usize;

    while offset < bytes.len() {
        assert!(
            offset + 4 <= bytes.len(),
            "truncated frame header at byte {offset} of {}",
            bytes.len()
        );
        let h0 = bytes[offset];
        let h1 = bytes[offset + 1];
        let h2 = bytes[offset + 2];
        let h3 = bytes[offset + 3];
        assert_eq!(h0, 0xFF, "invalid frame sync high byte at {offset}");
        assert_eq!(h1 & 0xE0, 0xE0, "invalid frame sync low bits at {offset}");

        let version_bits = (h1 >> 3) & 0x03;
        let layer_bits = (h1 >> 1) & 0x03;
        assert_eq!(layer_bits, 0x01, "expected Layer III frame at {offset}");

        let bitrate_idx = ((h2 >> 4) & 0x0F) as usize;
        let sr_idx = ((h2 >> 2) & 0x03) as usize;
        let padding = ((h2 >> 1) & 0x01) as usize;
        let channel_mode = (h3 >> 6) & 0x03;

        let (sr, bitrate_kbps, coeff) = match version_bits {
            0x03 => {
                const SR: [u32; 3] = [44_100, 48_000, 32_000];
                const BR: [u32; 15] = [
                    0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
                ];
                (SR[sr_idx], BR[bitrate_idx], 144usize)
            }
            0x02 => {
                const SR: [u32; 3] = [22_050, 24_000, 16_000];
                const BR: [u32; 15] =
                    [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160];
                (SR[sr_idx], BR[bitrate_idx], 72usize)
            }
            0x00 => {
                const SR: [u32; 3] = [11_025, 12_000, 8_000];
                const BR: [u32; 15] =
                    [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160];
                (SR[sr_idx], BR[bitrate_idx], 72usize)
            }
            other => panic!("reserved MPEG version bits {other} at {offset}"),
        };
        assert!(bitrate_kbps > 0, "free bitrate not expected at {offset}");
        let frame_len = (coeff * (bitrate_kbps as usize) * 1_000) / (sr as usize) + padding;
        assert!(
            offset + frame_len <= bytes.len(),
            "frame at {offset} with length {frame_len} exceeds buffer length {}",
            bytes.len()
        );
        let frame_slice = &bytes[offset..offset + frame_len];
        if frame_slice.windows(4).any(|w| w == b"Xing" || w == b"Info") {
            info_tag_frames += 1;
        }
        let ch = if channel_mode == 0x03 { 1 } else { 2 };
        if frame_count == 0 {
            sample_rate_hz = sr;
            channels = ch;
        } else {
            assert_eq!(sr, sample_rate_hz, "sample rate changed mid-stream");
            assert_eq!(ch, channels, "channel count changed mid-stream");
        }
        frame_count += 1;
        offset += frame_len;
    }

    ParsedMp3Summary {
        frame_count,
        sample_rate_hz,
        channels,
        has_info_tag: info_tag_frames > 0,
        info_tag_frames,
    }
}

#[test]
fn mp3_encodes_16khz_mono_speech_smaller_than_wav_with_valid_frames() {
    let encoding = default_encoding();
    let chunk = sine_chunk(16_000, 1, 1.5, 440.0);
    let wav = encode_audio(&chunk, AudioFormat::WavPcm16, &encoding).expect("valid wav");
    let mp3 = encode_audio(&chunk, AudioFormat::Mp3, &encoding).expect("valid mp3");

    assert!(
        mp3.len() < wav.len() / 2,
        "expected MP3 ({} bytes) to be well under half of WAV ({} bytes)",
        mp3.len(),
        wav.len()
    );

    let summary = parse_mp3_frames(&mp3);
    assert_eq!(summary.sample_rate_hz, 16_000);
    assert_eq!(summary.channels, 1);
    assert!(
        summary.frame_count >= 40,
        "1.5s at 16kHz (576 samples/frame) should contain at least 40 frames, got {}",
        summary.frame_count
    );
    assert!(summary.has_info_tag, "expected Xing/Info header frame");
    assert_eq!(
        summary.info_tag_frames, 1,
        "expected exactly one Xing/Info header frame without duplication"
    );
}

#[test]
fn mp3_handles_44100hz_stereo_short_clips_and_non_finite_samples() {
    let encoding = default_encoding();
    let stereo = sine_chunk(44_100, 2, 0.5, 660.0);
    let mp3 = encode_audio(&stereo, AudioFormat::Mp3, &encoding).expect("valid stereo mp3");
    let summary = parse_mp3_frames(&mp3);
    assert!(
        matches!(summary.sample_rate_hz, 24_000 | 32_000 | 44_100),
        "unexpected MPEG output rate {}",
        summary.sample_rate_hz
    );
    assert_eq!(summary.channels, 2);
    assert!(summary.frame_count >= 15);
    assert_eq!(summary.info_tag_frames, 1);

    let high_bitrate = EncodingTuning {
        mp3_bitrate_kbps: 128,
    };
    let stereo_128 =
        encode_audio(&stereo, AudioFormat::Mp3, &high_bitrate).expect("valid 128 kbps stereo mp3");
    let summary_128 = parse_mp3_frames(&stereo_128);
    assert_eq!(summary_128.sample_rate_hz, 44_100);
    assert_eq!(summary_128.channels, 2);
    assert_eq!(summary_128.info_tag_frames, 1);

    let short_dirty = AudioChunk::new(vec![0.0, f32::NAN, f32::INFINITY, -2.5, 0.25], 16_000, 1);
    let short_mp3 = encode_audio(&short_dirty, AudioFormat::Mp3, &encoding)
        .expect("short clip with non-finite samples should encode");
    let short_summary = parse_mp3_frames(&short_mp3);
    assert_eq!(short_summary.sample_rate_hz, 16_000);
    assert_eq!(short_summary.channels, 1);
    assert!(short_summary.frame_count >= 1);
}

#[test]
fn mp3_rejects_empty_audio_excess_channels_and_invalid_bitrate() {
    let encoding = default_encoding();
    for chunk in [
        AudioChunk::new(Vec::new(), 16_000, 1),
        AudioChunk::new(vec![0.0; 6], 16_000, 3),
    ] {
        let err = encode_audio(&chunk, AudioFormat::Mp3, &encoding).expect_err("must reject");
        assert_eq!(err.kind, ErrorKind::Validation);
    }

    let invalid_encoding = EncodingTuning {
        mp3_bitrate_kbps: 0,
    };
    let chunk = sine_chunk(16_000, 1, 0.2, 440.0);
    let err = encode_audio(&chunk, AudioFormat::Mp3, &invalid_encoding)
        .expect_err("invalid bitrate must fail");
    assert_eq!(err.kind, ErrorKind::Validation);
}

#[cfg(target_os = "macos")]
#[test]
fn mp3_decodes_with_expected_duration_and_amplitude_via_system_decoder() {
    use std::fs;
    use std::process::Command;

    let encoding = default_encoding();
    let chunk = sine_chunk(16_000, 1, 1.5, 440.0);
    let mp3 = encode_audio(&chunk, AudioFormat::Mp3, &encoding).expect("valid mp3");

    let dir = std::env::temp_dir().join(format!("voicedeck-mp3-decode-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let mp3_path = dir.join("tone.mp3");
    let wav_path = dir.join("decoded.wav");
    fs::write(&mp3_path, &mp3).unwrap();

    let status = Command::new("afconvert")
        .args(["-f", "WAVE", "-d", "LEI16@16000"])
        .arg(&mp3_path)
        .arg(&wav_path)
        .status()
        .expect("run afconvert");
    assert!(status.success(), "system decoder failed on encoded MP3");

    let decoded_wav = fs::read(&wav_path).unwrap();
    let _ = fs::remove_dir_all(&dir);
    let data_pos = decoded_wav
        .windows(4)
        .position(|w| w == b"data")
        .expect("data chunk in decoded wav");
    let data_len =
        u32::from_le_bytes(decoded_wav[data_pos + 4..data_pos + 8].try_into().unwrap()) as usize;
    let pcm_bytes = &decoded_wav[data_pos + 8..data_pos + 8 + data_len];
    let samples: Vec<f32> = pcm_bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&pair| f32::from(i16::from_le_bytes(pair)) / 32_768.0)
        .collect();

    let decoded_secs = samples.len() as f32 / 16_000.0;
    assert!(
        (1.4..=1.65).contains(&decoded_secs),
        "decoded duration {decoded_secs:.3}s outside expected ~1.5s window"
    );
    let peak = samples.iter().fold(0.0f32, |acc, &s| acc.max(s.abs()));
    assert!(
        (0.3..=0.7).contains(&peak),
        "decoded 0.5-amplitude sine peak {peak:.3} out of expected range"
    );
}
