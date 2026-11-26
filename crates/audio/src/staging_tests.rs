use std::f32::consts::PI;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use dictation_types::{AudioChunk, AudioFormat};

use crate::{AudioStager, EncodingTuning, decode_audio, encode_audio, recover_staged_wav};

fn unique_temp_path(name: &str) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(1);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voicedeck-audio-staging-test-{}-{n}",
        std::process::id()
    ));
    let _ = fs::create_dir_all(&dir);
    dir.join(name)
}

fn sine_wave(sample_rate_hz: u32, duration_ms: u32) -> Vec<f32> {
    let frames = (u64::from(sample_rate_hz) * u64::from(duration_ms) / 1000) as usize;
    (0..frames)
        .map(|i| {
            let t = i as f32 / sample_rate_hz as f32;
            (2.0 * PI * 440.0 * t).sin() * 0.4
        })
        .collect()
}

#[test]
fn decode_audio_round_trips_wav_and_mp3_recordings() {
    let samples = sine_wave(16_000, 600);
    let chunk = AudioChunk::new(samples.clone(), 16_000, 1);
    let tuning = EncodingTuning {
        mp3_bitrate_kbps: 64,
    };

    let wav_bytes = encode_audio(&chunk, AudioFormat::WavPcm16, &tuning).unwrap();
    let wav_decoded = decode_audio(&wav_bytes, Some("wav")).unwrap();
    assert_eq!(wav_decoded.sample_rate_hz, 16_000);
    assert_eq!(wav_decoded.channels, 1);
    assert_eq!(wav_decoded.samples.len(), samples.len());
    let max_diff = wav_decoded
        .samples
        .iter()
        .zip(&samples)
        .map(|(a, b)| (a - b).abs())
        .fold(0.0_f32, f32::max);
    assert!(max_diff < 0.001, "wav diff too large: {max_diff}");

    let mp3_bytes = encode_audio(&chunk, AudioFormat::Mp3, &tuning).unwrap();
    let mp3_decoded = decode_audio(&mp3_bytes, Some("mp3")).unwrap();
    assert_eq!(mp3_decoded.sample_rate_hz, 16_000);
    assert_eq!(mp3_decoded.channels, 1);
    assert!(
        mp3_decoded.samples.len() >= samples.len() / 2,
        "decoded MP3 too short: {}",
        mp3_decoded.samples.len()
    );
    let peak = mp3_decoded
        .samples
        .iter()
        .map(|s| s.abs())
        .fold(0.0_f32, f32::max);
    assert!(peak > 0.2, "decoded MP3 signal lost: peak={peak}");
}

#[test]
fn audio_stager_recovers_interrupted_recording_with_unpatched_header_and_trailing_byte() {
    let path = unique_temp_path("in-progress-crash.wav.part");
    let samples = sine_wave(16_000, 1200);
    let mut stager = AudioStager::create(path.clone(), 16_000, 1).unwrap();
    stager.append(&samples[..8000]).unwrap();
    stager.append(&samples[8000..]).unwrap();
    let saved_path = stager.close().unwrap();

    let mut raw = fs::read(&saved_path).unwrap();
    raw.push(0x7f);
    fs::write(&saved_path, &raw).unwrap();

    let recovered = recover_staged_wav(&saved_path)
        .unwrap()
        .expect("audio frames must be recovered");
    assert_eq!(recovered.sample_rate_hz, 16_000);
    assert_eq!(recovered.channels, 1);
    assert_eq!(recovered.samples.len(), samples.len());

    let _ = fs::remove_dir_all(path.parent().unwrap());
}

#[test]
fn audio_stager_header_only_recovers_as_none_and_discard_removes_file() {
    let empty_path = unique_temp_path("in-progress-empty.wav.part");
    let stager = AudioStager::create(empty_path.clone(), 16_000, 1).unwrap();
    let closed = stager.close().unwrap();
    assert_eq!(recover_staged_wav(&closed).unwrap(), None);
    let _ = fs::remove_dir_all(empty_path.parent().unwrap());

    let cancel_path = unique_temp_path("in-progress-cancel.wav.part");
    let mut stager = AudioStager::create(cancel_path.clone(), 16_000, 1).unwrap();
    stager.append(&[0.1, -0.1, 0.2]).unwrap();
    stager.discard();
    assert!(!cancel_path.exists());
    let _ = fs::remove_dir_all(cancel_path.parent().unwrap());
}
