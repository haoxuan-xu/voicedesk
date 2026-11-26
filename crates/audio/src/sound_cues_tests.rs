use cpal::{ErrorKind as DeviceErrorKind, SampleFormat};
use dictation_api::SoundCuePlayer;
use dictation_types::{AudioChunk, SoundCue, SoundCuePlayback};

use super::{
    CpalSoundCuePlayer, cue_chunk, is_fatal_output_error, prepare_output_frames, volume_gain,
    writer_for,
};
use crate::wav::decode_wav_pcm16_mono;
use crate::{AudioConfig, encode_audio};

#[test]
fn bundled_sound_cues_decode_as_short_click_free_48khz_mono_audio() {
    let expected = [
        (SoundCue::Start, 95),
        (SoundCue::Stop, 95),
        (SoundCue::Error, 140),
    ];
    for (cue, expected_ms) in expected {
        let chunk = cue_chunk(cue).expect("bundled WAV should decode");
        assert_eq!(chunk.sample_rate_hz, 48_000, "{cue}");
        assert_eq!(chunk.channels, 1, "{cue}");
        assert_eq!(chunk.duration_ms(), expected_ms, "{cue}");
        assert!(!chunk.samples.is_empty());

        let peak = chunk
            .samples
            .iter()
            .copied()
            .map(f32::abs)
            .fold(0.0_f32, f32::max);
        assert!(
            (0.25..=0.65).contains(&peak),
            "{cue} peak {peak} should stay gentle and audible"
        );
        assert!(
            chunk.samples.first().copied().unwrap_or(1.0).abs() < 0.001,
            "{cue} must start at zero to avoid clicks"
        );
        assert!(
            chunk.samples.last().copied().unwrap_or(1.0).abs() < 0.001,
            "{cue} must end at zero to avoid clicks"
        );
    }

    let start = cue_chunk(SoundCue::Start).unwrap();
    let stop = cue_chunk(SoundCue::Stop).unwrap();
    let error = cue_chunk(SoundCue::Error).unwrap();
    assert_ne!(start.samples, stop.samples);
    assert_ne!(start.samples, error.samples);
    assert_ne!(stop.samples, error.samples);
}

#[test]
fn wav_decoder_round_trips_encoded_pcm16_and_rejects_corrupt_inputs() {
    let original = AudioChunk::new(vec![0.0, 0.25, -0.5, 0.75, -0.25, 0.0], 16_000, 1);
    let encoding = AudioConfig::bundled().unwrap().encoding;
    let encoded =
        encode_audio(&original, dictation_types::AudioFormat::WavPcm16, &encoding).unwrap();
    let decoded = decode_wav_pcm16_mono(&encoded).unwrap();
    assert_eq!(decoded.sample_rate_hz, 16_000);
    assert_eq!(decoded.channels, 1);
    assert_eq!(decoded.samples.len(), original.samples.len());
    for (a, b) in original.samples.iter().zip(decoded.samples.iter()) {
        assert!((a - b).abs() < 0.001, "{a} vs {b}");
    }

    assert!(decode_wav_pcm16_mono(b"short").is_err());
    assert!(decode_wav_pcm16_mono(b"NOPE0000WAVEfmt ").is_err());
    let mut bad_format = encoded.clone();
    bad_format[20] = 3; // IEEE float instead of PCM16
    assert!(decode_wav_pcm16_mono(&bad_format).is_err());
}

#[test]
fn volume_gain_and_prepare_output_frames_scale_resample_and_expand_channels() {
    assert_eq!(volume_gain(0), 0.0);
    assert!((volume_gain(50) - 0.25).abs() < 1e-6);
    assert!((volume_gain(100) - 1.0).abs() < 1e-6);
    assert!((volume_gain(250) - 1.0).abs() < 1e-6);

    let resampling = AudioConfig::bundled().unwrap().resampling;
    let cue = cue_chunk(SoundCue::Start).unwrap();

    let silent = prepare_output_frames(cue, 48_000, 2, 0, &resampling).unwrap();
    assert!(silent.is_empty());

    let stereo = prepare_output_frames(cue, 48_000, 2, 100, &resampling).unwrap();
    assert_eq!(stereo.len(), cue.samples.len() * 2);
    for (i, frame) in stereo.as_chunks::<2>().0.iter().enumerate() {
        assert!((frame[0] - cue.samples[i]).abs() < 1e-6);
        assert_eq!(frame[0], frame[1]);
    }

    let half = prepare_output_frames(cue, 48_000, 1, 50, &resampling).unwrap();
    let expected_peak = cue
        .samples
        .iter()
        .copied()
        .map(f32::abs)
        .fold(0.0_f32, f32::max)
        * volume_gain(50);
    let actual_peak = half.iter().copied().map(f32::abs).fold(0.0_f32, f32::max);
    assert!((actual_peak - expected_peak).abs() < 1e-5);

    let resampled = prepare_output_frames(cue, 44_100, 2, 70, &resampling).unwrap();
    let duration_ms = (resampled.len() / 2) as u64 * 1_000 / 44_100;
    assert!(
        (90..=100).contains(&duration_ms),
        "expected ~95 ms after resampling to 44.1 kHz, got {duration_ms} ms"
    );
}

#[test]
fn writer_supports_every_standard_cpal_sample_format() {
    let formats = [
        SampleFormat::F32,
        SampleFormat::F64,
        SampleFormat::I8,
        SampleFormat::I16,
        SampleFormat::I24,
        SampleFormat::I32,
        SampleFormat::I64,
        SampleFormat::U8,
        SampleFormat::U16,
        SampleFormat::U24,
        SampleFormat::U32,
        SampleFormat::U64,
    ];
    for format in formats {
        assert!(
            writer_for(format).is_some(),
            "missing output sample writer for {format}"
        );
    }
}

#[test]
fn player_rejects_invalid_volume_and_skips_zero_volume_without_device() {
    let config = AudioConfig::bundled().unwrap();
    let player = CpalSoundCuePlayer::new(config.resampling, config.cues).unwrap();

    let invalid = SoundCuePlayback::new(SoundCue::Start, None, 101);
    assert!(player.play(&invalid, true).is_err());

    let silent = SoundCuePlayback::new(SoundCue::Start, None, 0);
    player
        .play(&silent, true)
        .expect("0% volume should be a clean no-op");
}

#[test]
fn transient_output_glitches_do_not_abort_cue_playback() {
    assert!(!is_fatal_output_error(DeviceErrorKind::Xrun));
    assert!(!is_fatal_output_error(DeviceErrorKind::DeviceChanged));
    assert!(!is_fatal_output_error(DeviceErrorKind::RealtimeDenied));
    assert!(is_fatal_output_error(DeviceErrorKind::DeviceNotAvailable));
    assert!(is_fatal_output_error(DeviceErrorKind::StreamInvalidated));
}

#[test]
#[ignore = "plays audible cues on the host default audio output device"]
fn host_plays_bundled_cues_and_lists_output_devices() {
    let config = AudioConfig::bundled().unwrap();
    let player = CpalSoundCuePlayer::new(config.resampling, config.cues).unwrap();
    let devices = player.list_output_devices().expect("list output devices");
    assert!(!devices.is_empty());
    for cue in SoundCue::ALL {
        player
            .play(&SoundCuePlayback::new(cue, None, 40), true)
            .unwrap_or_else(|err| panic!("failed playing {cue}: {err}"));
    }
}
