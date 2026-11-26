use std::f32::consts::PI;

use audio::{AudioConfig, NeuralSpeechScorer, VoiceDetector, loudness};
use dictation_types::AudioChunk;

const SAMPLE_RATE_HZ: u32 = 16_000;

/// Deterministic pseudo-random sequence in [-1, 1] for reproducible noise synthesis.
fn lcg_white_noise(seed: u64, frames: usize) -> Vec<f32> {
    let mut state = seed;
    (0..frames)
        .map(|_| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            let unit = ((state >> 33) as f32) / (u32::MAX as f32 / 2.0);
            unit * 2.0 - 1.0
        })
        .collect()
}

/// Low-pass colored noise with subtle mains hum, resembling typical room ambience at `target_rms`.
fn ambient_noise(seed: u64, frames: usize, target_rms: f32) -> Vec<f32> {
    let white = lcg_white_noise(seed, frames);
    let mut out = vec![0.0f32; frames];
    let mut y1 = 0.0f32;
    let mut y2 = 0.0f32;
    for (i, &w) in white.iter().enumerate() {
        y1 = 0.94 * y1 + 0.06 * w;
        y2 = 0.80 * y2 + 0.20 * y1;
        let t = i as f32 / SAMPLE_RATE_HZ as f32;
        let hum = 0.12 * (2.0 * PI * 60.0 * t).sin() + 0.08 * (2.0 * PI * 120.0 * t).sin();
        out[i] = y2 + 0.15 * w + 0.2 * hum;
    }
    let current = loudness(&out);
    if current > 0.0 {
        let gain = target_rms / current;
        for sample in &mut out {
            *sample = (*sample * gain).clamp(-1.0, 1.0);
        }
    }
    out
}

/// Synthesizes a harmonic formant signal with syllabic envelope modulation scaled to `target_rms`.
fn formant_speech(frames: usize, target_rms: f32) -> Vec<f32> {
    let mut out = vec![0.0f32; frames];
    let mut phase = 0.0f32;
    for (i, slot) in out.iter_mut().enumerate() {
        let t = i as f32 / SAMPLE_RATE_HZ as f32;
        let f0 = 135.0 + 25.0 * (2.0 * PI * 1.3 * t).sin();
        phase += f0 / SAMPLE_RATE_HZ as f32;
        if phase >= 1.0 {
            phase -= 1.0;
        }
        let envelope = 0.5 - 0.5 * (2.0 * PI * 3.5 * t).cos();
        let f1 = 550.0 + 150.0 * (2.0 * PI * 0.9 * t).sin();
        let f2 = 1_400.0 + 350.0 * (2.0 * PI * 1.1 * t).cos();
        let f3 = 2_500.0;
        let mut val = 0.0f32;
        for harmonic in 1..=28 {
            let freq = f0 * harmonic as f32;
            let w1 = (-((freq - f1) / 140.0).powi(2)).exp();
            let w2 = 0.7 * (-((freq - f2) / 220.0).powi(2)).exp();
            let w3 = 0.35 * (-((freq - f3) / 300.0).powi(2)).exp();
            let weight = (w1 + w2 + w3) / (1.0 + 0.04 * harmonic as f32);
            val += weight * (2.0 * PI * phase * harmonic as f32).sin();
        }
        *slot = val * envelope;
    }
    let current = loudness(&out);
    if current > 0.0 {
        let gain = target_rms / current;
        for sample in &mut out {
            *sample = (*sample * gain).clamp(-1.0, 1.0);
        }
    }
    out
}

fn bundled_detector() -> VoiceDetector<NeuralSpeechScorer> {
    let config = AudioConfig::bundled().expect("bundled audio config loads");
    VoiceDetector::new(
        config.voice_detection,
        NeuralSpeechScorer::new(),
        config.resampling,
    )
    .expect("bundled voice detector builds")
}

#[test]
fn bundled_detector_ignores_typical_ambient_noise_floors() {
    let mut detector = bundled_detector();
    for (seed, duration_ms, noise_rms) in [
        (7, 500, 0.0010),
        (11, 500, 0.0020),
        (17, 4_000, 0.0012),
        (23, 4_000, 0.0022),
    ] {
        let frames = (SAMPLE_RATE_HZ as usize * duration_ms) / 1_000;
        let noise = ambient_noise(seed, frames, noise_rms);
        let spans = detector
            .detect(&AudioChunk::new(noise, SAMPLE_RATE_HZ, 1))
            .expect("detect runs");
        assert!(
            spans.is_empty(),
            "pure ambient noise (rms={noise_rms}, {duration_ms}ms) produced false speech spans: {spans:?}"
        );
    }
}

#[test]
fn bundled_detector_finds_normal_and_quiet_speech_without_triggering_on_surrounding_noise() {
    let mut detector = bundled_detector();
    let pad_ms = AudioConfig::bundled().unwrap().voice_detection.pad_ms as u64;
    let two_secs = 2 * SAMPLE_RATE_HZ as usize;

    let ref_rms = 0.1f32;
    let ref_speech = formant_speech(two_secs, ref_rms);
    let leading_noise = ambient_noise(31, two_secs, 0.0012);
    let speech_bg = ambient_noise(37, two_secs, 0.0012);
    let trailing_noise = ambient_noise(41, two_secs, 0.0012);

    for speech_rms in [0.05f32, 0.015, 0.008] {
        let scale = speech_rms / ref_rms;
        let mut samples = leading_noise.clone();
        samples.extend(
            ref_speech
                .iter()
                .zip(speech_bg.iter())
                .map(|(&s, &n)| (s * scale + n).clamp(-1.0, 1.0)),
        );
        samples.extend_from_slice(&trailing_noise);

        let spans = detector
            .detect(&AudioChunk::new(samples, SAMPLE_RATE_HZ, 1))
            .expect("detect runs");
        assert!(
            !spans.is_empty(),
            "speech at rms={speech_rms} was missed entirely"
        );
        for span in &spans {
            assert!(
                span.end_ms() > 2_000 && span.start_ms() < 4_000,
                "speech_rms={speech_rms}: span {span:?} lies purely inside leading or trailing noise"
            );
            assert!(
                span.start_ms() >= 2_000u64.saturating_sub(pad_ms + 50),
                "speech_rms={speech_rms}: span {span:?} started too early inside leading noise"
            );
            assert!(
                span.end_ms() <= 4_000 + pad_ms + 250,
                "speech_rms={speech_rms}: span {span:?} extended too far into trailing noise"
            );
        }
    }
}
