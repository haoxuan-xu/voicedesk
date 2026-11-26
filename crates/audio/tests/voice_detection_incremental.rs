use audio::{AudioConfig, NeuralSpeechScorer, VoiceDetector, loudness, quietest_cut};
use dictation_types::AudioChunk;
use std::f32::consts::PI;

const RATE: u32 = 16_000;

fn synthetic_speech(frames: usize, target_rms: f32) -> Vec<f32> {
    let mut out = vec![0.0f32; frames];
    let mut phase = 0.0f32;
    for (i, slot) in out.iter_mut().enumerate() {
        let t = i as f32 / RATE as f32;
        let f0 = 140.0 + 20.0 * (2.0 * PI * 1.2 * t).sin();
        phase += f0 / RATE as f32;
        if phase >= 1.0 {
            phase -= 1.0;
        }
        let env = 0.5 - 0.5 * (2.0 * PI * 3.5 * t).cos();
        let f1 = 550.0 + 140.0 * (2.0 * PI * 0.9 * t).sin();
        let f2 = 1_450.0 + 300.0 * (2.0 * PI * 1.1 * t).cos();
        let mut val = 0.0f32;
        for h in 1..=24 {
            let freq = f0 * h as f32;
            let w1 = (-((freq - f1) / 140.0).powi(2)).exp();
            let w2 = 0.7 * (-((freq - f2) / 220.0).powi(2)).exp();
            val += ((w1 + w2) / (1.0 + 0.04 * h as f32)) * (2.0 * PI * phase * h as f32).sin();
        }
        *slot = val * env;
    }
    let cur = loudness(&out);
    if cur > 0.0 {
        let gain = target_rms / cur;
        for s in &mut out {
            *s = (*s * gain).clamp(-1.0, 1.0);
        }
    }
    out
}

#[test]
fn incremental_voice_detector_matches_full_detect_across_appends_and_resets() {
    let audio_config = AudioConfig::bundled().unwrap();
    let mut unpadded = audio_config.voice_detection.clone();
    unpadded.pad_ms = 0;

    let mut inc = VoiceDetector::new(
        unpadded.clone(),
        NeuralSpeechScorer::new(),
        audio_config.resampling.clone(),
    )
    .unwrap();
    let mut full = VoiceDetector::new(
        unpadded,
        NeuralSpeechScorer::new(),
        audio_config.resampling.clone(),
    )
    .unwrap();

    let mut recording = vec![0.0f32; 6_400];
    recording.extend(synthetic_speech(19_200, 0.06));
    recording.extend(vec![0.0f32; 9_600]);
    recording.extend(synthetic_speech(16_000, 0.06));
    recording.extend(vec![0.0f32; 6_400]);

    let step = 1_600usize;
    let mut end = step;
    while end <= recording.len() {
        let chunk = AudioChunk::new(recording[..end].to_vec(), RATE, 1);
        let inc_spans = inc.detect_incremental(&chunk).unwrap();
        if end.is_multiple_of(256) {
            let full_spans = full.detect(&chunk).unwrap();
            assert_eq!(
                inc_spans, full_spans,
                "incremental spans diverged from full detect at {end} samples"
            );
        }
        end += step;
    }

    let after_cut = AudioChunk::new(recording[30_720..].to_vec(), RATE, 1);
    let inc_after = inc.detect_incremental(&after_cut).unwrap();
    let full_after = full.detect(&after_cut).unwrap();
    assert_eq!(inc_after, full_after);
    assert_eq!(inc_after.len(), 1);
}

#[test]
fn quietest_cut_picks_the_silent_dip_inside_the_allowed_range() {
    let total = 6 * RATE as usize;
    let mut samples = vec![0.25f32; total];
    for s in &mut samples[16_000..19_200] {
        *s = 0.0;
    }
    let dip_start = 64_000usize;
    let dip_end = 66_560usize;
    for s in &mut samples[dip_start..dip_end] {
        *s = 0.0005;
    }

    let from = 3 * RATE as usize;
    let to = 5 * RATE as usize;
    let cut = quietest_cut(&samples, RATE, 100, from, to);
    assert!(
        cut >= dip_start && cut <= dip_end,
        "expected cut inside {dip_start}..={dip_end}, got {cut}"
    );
}
