use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use audio::{AudioConfig, NeuralSpeechScorer, SpeechSpan, VoiceDetector, keep_speech, loudness};
use dictation_api::AsrEngine;
use dictation_types::{AsrOptions, AudioChunk, Languages};

pub(super) const ENV_TEST_WAVS: &str = "VOICEDECK_VAD_TEST_WAVS";

/// Attenuation tiers (dB) spanning soft to very-quiet speech down to p90 100 ms RMS ~0.0015-0.003,
/// staying above the ~0.001 (~-38 dB) drop-off boundary where neural VAD begins losing words.
const QUIET_ATTENUATION_DB: [f32; 4] = [18.0, 24.0, 30.0, 34.0];

/// Minimum overlap of each unattenuated speech span at quiet levels (-18 to -34 dB): allows minor
/// shrinkage on soft trailing breaths while catching any dropped utterance or clipped edge word.
const MIN_QUIET_SPAN_COVERAGE: f32 = 0.85;

/// Minimum total frame overlap against unattenuated speech spans: prevents a detector from passing
/// by triggering on only a small fragment of the recording.
const MIN_QUIET_TOTAL_COVERAGE: f32 = 0.90;

/// Minimum unpadded (`pad_ms = 0`) overlap against unattenuated unpadded speech spans: ensures
/// pre/post padding cannot hide interior words missed by quiet VAD.
const MIN_QUIET_UNPADDED_COVERAGE: f32 = 0.75;

pub(super) fn require_env(name: &str) -> String {
    env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| panic!("{name} must be set to run this real-recording test"))
}

pub(super) fn read_wav_mono(path: &Path) -> (Vec<f32>, u32) {
    let bytes = fs::read(path)
        .unwrap_or_else(|err| panic!("failed to read WAV '{}': {err}", path.display()));
    assert!(
        bytes.len() >= 44 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WAVE",
        "not a RIFF/WAVE file: {}",
        path.display()
    );
    let mut pos = 12usize;
    let mut audio_format = 0u16;
    let mut channels = 0u16;
    let mut sample_rate = 0u32;
    let mut bits_per_sample = 0u16;
    let mut data_slice: Option<&[u8]> = None;
    while pos + 8 <= bytes.len() {
        let chunk_id = &bytes[pos..pos + 4];
        let chunk_size = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().unwrap()) as usize;
        pos += 8;
        assert!(pos + chunk_size <= bytes.len(), "truncated WAV chunk");
        if chunk_id == b"fmt " && chunk_size >= 16 {
            audio_format = u16::from_le_bytes(bytes[pos..pos + 2].try_into().unwrap());
            channels = u16::from_le_bytes(bytes[pos + 2..pos + 4].try_into().unwrap());
            sample_rate = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().unwrap());
            bits_per_sample = u16::from_le_bytes(bytes[pos + 14..pos + 16].try_into().unwrap());
        } else if chunk_id == b"data" {
            data_slice = Some(&bytes[pos..pos + chunk_size]);
            break;
        }
        pos += chunk_size + (chunk_size & 1);
    }
    assert_eq!(channels, 1, "expected mono WAV, got {channels} channels");
    let data = data_slice.expect("WAV file missing data chunk");
    let samples = match (audio_format, bits_per_sample) {
        (1, 16) => data
            .as_chunks::<2>()
            .0
            .iter()
            .map(|frame| f32::from(i16::from_le_bytes(*frame)) / 32768.0)
            .collect(),
        (3, 32) => data
            .as_chunks::<4>()
            .0
            .iter()
            .map(|frame| f32::from_le_bytes(*frame))
            .collect(),
        _ => panic!("unsupported WAV encoding: format={audio_format}, bits={bits_per_sample}"),
    };
    (samples, sample_rate)
}

/// Counts non-whitespace, non-punctuation characters in a language-agnostic way.
pub(super) fn content_char_count(text: &str) -> usize {
    text.chars().filter(|ch| ch.is_alphanumeric()).count()
}

/// 90th-percentile RMS across 100 ms windows, representing typical speaking level.
fn speech_level_p90_100ms(samples: &[f32], sample_rate_hz: u32) -> f32 {
    let win = (sample_rate_hz as usize / 10).max(1);
    let mut levels: Vec<f32> = samples
        .chunks(win)
        .filter(|chunk| !chunk.is_empty())
        .map(loudness)
        .collect();
    if levels.is_empty() {
        return 0.0;
    }
    levels.sort_by(|a, b| a.total_cmp(b));
    let idx = ((levels.len() * 90) / 100).min(levels.len() - 1);
    levels[idx]
}

/// Frames of `base` covered by at least one span in `candidate`.
fn covered_frames_of(base: &SpeechSpan, candidate: &[SpeechSpan]) -> usize {
    candidate
        .iter()
        .map(|span| {
            let start = base.start_frame.max(span.start_frame);
            let end = base.end_frame.min(span.end_frame);
            end.saturating_sub(start)
        })
        .sum()
}

pub(super) struct QuietAsrCheck<'a> {
    pub(super) engine: &'a dyn AsrEngine,
    pub(super) languages: &'a Languages,
    pub(super) base_chars: usize,
    pub(super) min_chars: usize,
}

pub(super) struct QuietDetectors {
    pub(super) padded: VoiceDetector<NeuralSpeechScorer>,
    pub(super) unpadded: VoiceDetector<NeuralSpeechScorer>,
}

impl QuietDetectors {
    pub(super) fn new(audio_config: &AudioConfig) -> Self {
        let padded = VoiceDetector::new(
            audio_config.voice_detection.clone(),
            NeuralSpeechScorer::new(),
            audio_config.resampling.clone(),
        )
        .expect("build voice detector");
        let mut unpadded_cfg = audio_config.voice_detection.clone();
        unpadded_cfg.pad_ms = 0;
        let unpadded = VoiceDetector::new(
            unpadded_cfg,
            NeuralSpeechScorer::new(),
            audio_config.resampling.clone(),
        )
        .expect("build unpadded voice detector");
        Self { padded, unpadded }
    }

    /// Verifies attenuated quiet recordings cover unattenuated speech spans (both padded and
    /// unpadded) and, when `asr` is supplied, retain words after trimming original audio strictly
    /// to the spans found at -30 dB and -34 dB.
    pub(super) fn check_coverage(
        &mut self,
        name: &str,
        full_chunk: &AudioChunk,
        base_spans: &[SpeechSpan],
        base_unpadded: &[SpeechSpan],
        asr: Option<&QuietAsrCheck<'_>>,
        failures: &mut Vec<String>,
    ) {
        let base_total: usize = base_spans.iter().map(SpeechSpan::frames).sum();
        let base_unpadded_total: usize = base_unpadded.iter().map(SpeechSpan::frames).sum();
        assert!(
            base_total > 0 && base_unpadded_total > 0,
            "{name}: unattenuated detection found no speech"
        );

        for attenuation_db in QUIET_ATTENUATION_DB {
            let scale = 10.0f32.powf(-attenuation_db / 20.0);
            let quiet: Vec<f32> = full_chunk.samples.iter().map(|&s| s * scale).collect();
            let p90_level = speech_level_p90_100ms(&quiet, full_chunk.sample_rate_hz);
            let quiet_chunk = AudioChunk::new(quiet, full_chunk.sample_rate_hz, 1);

            let quiet_spans = self
                .padded
                .detect(&quiet_chunk)
                .expect("detect quiet speech spans");
            let quiet_unpadded = self
                .unpadded
                .detect(&quiet_chunk)
                .expect("detect unpadded quiet speech spans");

            let mut covered_total = 0usize;
            let mut worst_span_cov = 1.0f32;
            for (idx, base_span) in base_spans.iter().enumerate() {
                let cov_frames = covered_frames_of(base_span, &quiet_spans);
                covered_total += cov_frames;
                let span_cov = cov_frames as f32 / base_span.frames().max(1) as f32;
                worst_span_cov = worst_span_cov.min(span_cov);
                if span_cov < MIN_QUIET_SPAN_COVERAGE {
                    failures.push(format!(
                        "{name}: quiet -{attenuation_db:.0}dB (p90_100ms={p90_level:.5}) covered only {:.1}% of base span[{idx}] ({:.2}s..{:.2}s), below {:.0}%",
                        span_cov * 100.0,
                        base_span.start_ms() as f32 / 1000.0,
                        base_span.end_ms() as f32 / 1000.0,
                        MIN_QUIET_SPAN_COVERAGE * 100.0,
                    ));
                }
            }
            let total_cov = covered_total as f32 / base_total as f32;
            if total_cov < MIN_QUIET_TOTAL_COVERAGE {
                failures.push(format!(
                    "{name}: quiet -{attenuation_db:.0}dB (p90_100ms={p90_level:.5}) total span coverage {:.1}% fell below {:.0}%",
                    total_cov * 100.0,
                    MIN_QUIET_TOTAL_COVERAGE * 100.0,
                ));
            }

            let unpadded_covered: usize = base_unpadded
                .iter()
                .map(|base_span| covered_frames_of(base_span, &quiet_unpadded))
                .sum();
            let unpadded_cov = unpadded_covered as f32 / base_unpadded_total as f32;
            if unpadded_cov < MIN_QUIET_UNPADDED_COVERAGE {
                failures.push(format!(
                    "{name}: quiet -{attenuation_db:.0}dB (p90_100ms={p90_level:.5}) unpadded span coverage {:.1}% fell below {:.0}%",
                    unpadded_cov * 100.0,
                    MIN_QUIET_UNPADDED_COVERAGE * 100.0,
                ));
            }

            if let Some(check) = asr
                && attenuation_db >= 30.0
            {
                let kept =
                    keep_speech(full_chunk, &quiet_spans).expect("keep speech by quiet spans");
                let kept_text = if kept.samples.is_empty() {
                    String::new()
                } else {
                    check
                        .engine
                        .transcribe(&kept.samples, AsrOptions::new(check.languages.clone()))
                        .expect("transcribe audio trimmed to quiet VAD spans")
                        .raw_text
                };
                let kept_chars = content_char_count(&kept_text);
                eprintln!(
                    "  Quiet -{attenuation_db:.0}dB (p90_100ms={p90_level:.5}) => {} span(s), total_cov={:.1}%, min_span_cov={:.1}%, unpadded_cov={:.1}%, kept_chars={kept_chars}/{}: {kept_text}",
                    quiet_spans.len(),
                    total_cov * 100.0,
                    worst_span_cov * 100.0,
                    unpadded_cov * 100.0,
                    check.base_chars,
                );
                if kept_chars < check.min_chars {
                    failures.push(format!(
                        "{name}: quiet -{attenuation_db:.0}dB trimmed to detected spans lost words ({kept_chars} < {}): {kept_text:?}",
                        check.min_chars
                    ));
                }
            } else {
                eprintln!(
                    "  Quiet -{attenuation_db:.0}dB (p90_100ms={p90_level:.5}) => {} span(s), total_cov={:.1}%, min_span_cov={:.1}%, unpadded_cov={:.1}%",
                    quiet_spans.len(),
                    total_cov * 100.0,
                    worst_span_cov * 100.0,
                    unpadded_cov * 100.0,
                );
            }
        }
    }
}

#[test]
#[ignore = "requires real WAV recordings (set VOICEDECK_VAD_TEST_WAVS)"]
fn real_recordings_quiet_speech_covers_unattenuated_spans() {
    let wav_paths: Vec<PathBuf> = env::split_paths(&require_env(ENV_TEST_WAVS))
        .filter(|path| !path.as_os_str().is_empty())
        .collect();
    assert!(!wav_paths.is_empty(), "{ENV_TEST_WAVS} contained no paths");

    let audio_config = AudioConfig::bundled().expect("bundled audio config");
    let mut detectors = QuietDetectors::new(&audio_config);
    let mut failures = Vec::new();

    for wav_path in &wav_paths {
        let name = wav_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("unknown");
        let (samples, sample_rate_hz) = read_wav_mono(wav_path);
        let full_chunk = AudioChunk::new(samples, sample_rate_hz, 1);
        let base_spans = detectors
            .padded
            .detect(&full_chunk)
            .expect("detect baseline spans");
        let base_unpadded = detectors
            .unpadded
            .detect(&full_chunk)
            .expect("detect unpadded baseline spans");
        eprintln!(
            "\n=== {name} (p90_100ms={:.5}, base_spans={}, unpadded_spans={}) ===",
            speech_level_p90_100ms(&full_chunk.samples, sample_rate_hz),
            base_spans.len(),
            base_unpadded.len()
        );
        detectors.check_coverage(
            name,
            &full_chunk,
            &base_spans,
            &base_unpadded,
            None,
            &mut failures,
        );
    }

    assert!(
        failures.is_empty(),
        "quiet speech span coverage failed:\n{}",
        failures.join("\n")
    );
}
