#![cfg(feature = "sherpa-onnx")]

use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use asr_local::sherpa_onnx_diarization::SherpaOnnxDiarizer;
use asr_local::{RecognitionTuning, SherpaOnnxDiarizationSpec};
use dictation_api::SpeakerDiarizer;
use dictation_types::{DiarizationOptions, ErrorKind, ModelDescriptor, ModelKind, SpeakerSegment};
use model_store::ModelCatalog;

const ENV_MODEL_DIR: &str = "VOICEDECK_DIARIZATION_MODEL_DIR";
const ENV_WAV_A: &str = "VOICEDECK_DIARIZATION_WAV_A";
const ENV_WAV_B: &str = "VOICEDECK_DIARIZATION_WAV_B";

/// Silence inserted between speakers when concatenating the recordings.
const SILENCE_GAP_MS: u64 = 1_000;

/// Allowed boundary spill across a splice point for segment start/end timestamps.
/// Accounts for segmentation sliding-window framing (`windowShiftRatio = 0.1`) and bundled
/// post-processing (`minDurationOnSecs = 0.3`, `minDurationOffSecs = 0.5`), while staying
/// strictly smaller than `SILENCE_GAP_MS` so speaker A cannot spill into speaker B or vice versa.
const SWITCH_TOLERANCE_MS: u64 = 500;

fn evaluation_entry() -> ModelDescriptor {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../evaluation-models.json");
    let catalog = ModelCatalog::load(&path).expect("the evaluation catalog is valid");
    catalog
        .entries()
        .iter()
        .find(|entry| {
            entry.kind == ModelKind::Diarization
                && entry.engine == SherpaOnnxDiarizationSpec::new().engine_id()
        })
        .expect("the evaluation catalog has a diarization model")
        .clone()
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = env::temp_dir().join(format!(
        "voicedeck-diarization-test-{tag}-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

/// Parses a mono RIFF WAV file (16-bit PCM or 32-bit IEEE float) into normalized samples.
fn read_wav_mono(path: &Path) -> (Vec<f32>, u32) {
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

fn dominant_speaker_in(
    segments: &[SpeakerSegment],
    window_start_ms: u64,
    window_end_ms: u64,
) -> Option<u32> {
    let mut totals: BTreeMap<u32, u64> = BTreeMap::new();
    for seg in segments {
        let overlap_start = seg.start_ms.max(window_start_ms);
        let overlap_end = seg.end_ms.min(window_end_ms);
        if overlap_end > overlap_start {
            *totals.entry(seg.speaker).or_insert(0) += overlap_end - overlap_start;
        }
    }
    totals
        .into_iter()
        .max_by_key(|(_, duration)| *duration)
        .map(|(speaker, _)| speaker)
}

fn assert_time_ordered(segments: &[SpeakerSegment]) {
    for window in segments.windows(2) {
        assert!(
            window[0].start_ms <= window[1].start_ms,
            "segments are not sorted by start time: {:?} followed by {:?}",
            window[0],
            window[1]
        );
    }
    for seg in segments {
        assert!(
            seg.end_ms >= seg.start_ms,
            "invalid segment bounds: {seg:?}"
        );
    }
}

fn assert_two_speaker_separation(
    label: &str,
    segments: &[SpeakerSegment],
    a_end_ms: u64,
    b_start_ms: u64,
    total_ms: u64,
) {
    assert!(
        !segments.is_empty(),
        "{label}: diarizer returned no segments"
    );
    assert_time_ordered(segments);

    let speakers: BTreeSet<u32> = segments.iter().map(|s| s.speaker).collect();
    assert!(
        speakers.len() >= 2,
        "{label}: expected at least 2 speakers, got {:?} in {segments:?}",
        speakers
    );

    let speaker_a = dominant_speaker_in(segments, 0, a_end_ms)
        .unwrap_or_else(|| panic!("{label}: no speech detected during recording A"));
    let speaker_b = dominant_speaker_in(segments, b_start_ms, total_ms)
        .unwrap_or_else(|| panic!("{label}: no speech detected during recording B"));
    assert_ne!(
        speaker_a, speaker_b,
        "{label}: recordings A and B were assigned the same dominant speaker ({speaker_a}): {segments:?}"
    );

    let a_max_end = a_end_ms.saturating_add(SWITCH_TOLERANCE_MS);
    for seg in segments.iter().filter(|s| s.speaker == speaker_a) {
        assert!(
            seg.end_ms <= a_max_end,
            "{label}: speaker A segment {seg:?} extends past splice end + tolerance ({a_max_end}ms); splice=[{a_end_ms}ms..{b_start_ms}ms]"
        );
    }

    let b_min_start = b_start_ms.saturating_sub(SWITCH_TOLERANCE_MS);
    for seg in segments.iter().filter(|s| s.speaker == speaker_b) {
        assert!(
            seg.start_ms >= b_min_start,
            "{label}: speaker B segment {seg:?} starts before splice start - tolerance ({b_min_start}ms); splice=[{a_end_ms}ms..{b_start_ms}ms]"
        );
    }
}

fn assert_aba_separation(
    segments: &[SpeakerSegment],
    a1_end_ms: u64,
    b_start_ms: u64,
    b_end_ms: u64,
    a2_start_ms: u64,
    total_ms: u64,
) {
    assert!(!segments.is_empty(), "A-B-A: diarizer returned no segments");
    assert_time_ordered(segments);

    let speaker_a1 =
        dominant_speaker_in(segments, 0, a1_end_ms).expect("A-B-A: no speech in turn 1");
    let speaker_b =
        dominant_speaker_in(segments, b_start_ms, b_end_ms).expect("A-B-A: no speech in turn 2");
    let speaker_a2 =
        dominant_speaker_in(segments, a2_start_ms, total_ms).expect("A-B-A: no speech in turn 3");

    eprintln!(
        "A-B-A dominant speakers: turn1={speaker_a1} turn2={speaker_b} turn3={speaker_a2} ({} segments)",
        segments.len()
    );
    assert_ne!(
        speaker_a1, speaker_b,
        "A-B-A: speakers A and B must be distinct: {segments:?}"
    );
    assert_eq!(
        speaker_a1, speaker_a2,
        "A-B-A: speaker A returning in turn 3 should cluster with turn 1: {segments:?}"
    );

    let a1_max_end = a1_end_ms.saturating_add(SWITCH_TOLERANCE_MS);
    let b_min_start = b_start_ms.saturating_sub(SWITCH_TOLERANCE_MS);
    let b_max_end = b_end_ms.saturating_add(SWITCH_TOLERANCE_MS);
    let a2_min_start = a2_start_ms.saturating_sub(SWITCH_TOLERANCE_MS);

    for seg in segments.iter().filter(|s| s.speaker == speaker_a1) {
        assert!(
            seg.end_ms <= a1_max_end || seg.start_ms >= a2_min_start,
            "A-B-A: speaker A segment {seg:?} overlaps turn B window ({a1_max_end}ms..{a2_min_start}ms)"
        );
    }
    for seg in segments.iter().filter(|s| s.speaker == speaker_b) {
        assert!(
            seg.start_ms >= b_min_start && seg.end_ms <= b_max_end,
            "A-B-A: speaker B segment {seg:?} spills outside turn B window [{b_min_start}ms..{b_max_end}ms]"
        );
    }
}

#[test]
fn missing_model_files_fail_as_model_error() {
    let entry = evaluation_entry();
    let dir = temp_dir("missing-files");
    let tuning = RecognitionTuning::bundled().expect("bundled config loads");

    let err = SherpaOnnxDiarizer::load(&entry, &dir, &tuning)
        .err()
        .expect("missing model files must fail");
    assert_eq!(err.kind, ErrorKind::ModelStore, "{err}");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn invalid_tuning_fails_before_loading_files() {
    let entry = evaluation_entry();
    let dir = temp_dir("invalid-tuning");
    let mut tuning = RecognitionTuning::bundled().expect("bundled config loads");
    tuning.diarization.cluster_threshold = 0.0;

    let err = SherpaOnnxDiarizer::load(&entry, &dir, &tuning)
        .err()
        .expect("invalid tuning must fail");
    assert_eq!(err.kind, ErrorKind::Validation, "{err}");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn missing_engine_execution_provider_fails_as_validation_error() {
    let entry = evaluation_entry();
    let dir = temp_dir("missing-provider");
    for (_, relative) in &entry.named_paths {
        let path = dir.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent dir");
        }
        fs::write(&path, b"placeholder").expect("write placeholder");
    }
    let mut tuning = RecognitionTuning::bundled().expect("bundled config loads");
    let engine_id = SherpaOnnxDiarizationSpec::new().engine_id();
    tuning.execution_providers.remove(engine_id.as_str());

    let err = SherpaOnnxDiarizer::load(&entry, &dir, &tuning)
        .err()
        .expect("missing execution provider must fail");
    assert_eq!(err.kind, ErrorKind::Validation, "{err}");
    assert!(err.message.contains(engine_id.as_str()), "{err}");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
#[ignore = "requires diarization model and two speaker WAV recordings (set VOICEDECK_DIARIZATION_MODEL_DIR, VOICEDECK_DIARIZATION_WAV_A, VOICEDECK_DIARIZATION_WAV_B)"]
fn real_model_diarizes_two_concatenated_speakers_when_env_is_set() {
    let model_dir = env::var(ENV_MODEL_DIR)
        .unwrap_or_else(|_| panic!("{ENV_MODEL_DIR} must be set to run real diarization test"));
    let wav_a = env::var(ENV_WAV_A)
        .unwrap_or_else(|_| panic!("{ENV_WAV_A} must be set to run real diarization test"));
    let wav_b = env::var(ENV_WAV_B)
        .unwrap_or_else(|_| panic!("{ENV_WAV_B} must be set to run real diarization test"));

    let model_dir = PathBuf::from(model_dir);
    let (samples_a, rate_a) = read_wav_mono(Path::new(&wav_a));
    let (samples_b, rate_b) = read_wav_mono(Path::new(&wav_b));
    assert_eq!(
        rate_a, rate_b,
        "the two test recordings must share a sample rate"
    );

    let entry = evaluation_entry();
    let tuning = RecognitionTuning::bundled().expect("bundled config loads");

    let load_start = Instant::now();
    let diarizer =
        SherpaOnnxDiarizer::load(&entry, &model_dir, &tuning).expect("load real diarization model");
    let load_ms = load_start.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(diarizer.sample_rate_hz(), rate_a);

    let silence_samples = ((u64::from(rate_a) * SILENCE_GAP_MS) / 1_000) as usize;
    let a_end_ms = (samples_a.len() as u64 * 1_000) / u64::from(rate_a);
    let b_start_ms = a_end_ms + SILENCE_GAP_MS;

    let mut combined = Vec::with_capacity(samples_a.len() + silence_samples + samples_b.len());
    combined.extend_from_slice(&samples_a);
    combined.resize(samples_a.len() + silence_samples, 0.0);
    combined.extend_from_slice(&samples_b);
    let total_ms = (combined.len() as u64 * 1_000) / u64::from(rate_a);

    let auto_start = Instant::now();
    let auto_segments = diarizer
        .diarize(&combined, rate_a, DiarizationOptions::new())
        .expect("auto-clustered diarization");
    let auto_ms = auto_start.elapsed().as_secs_f64() * 1000.0;

    let hinted_start = Instant::now();
    let hinted_segments = diarizer
        .diarize(
            &combined,
            rate_a,
            DiarizationOptions::new().with_speaker_count_hint(2),
        )
        .expect("hinted diarization");
    let hinted_ms = hinted_start.elapsed().as_secs_f64() * 1000.0;

    eprintln!(
        "diarization real model: load={load_ms:.1}ms auto={auto_ms:.1}ms hinted={hinted_ms:.1}ms splice=[{a_end_ms}ms..{b_start_ms}ms] total={total_ms}ms"
    );
    eprintln!("auto segments ({}):", auto_segments.len());
    for seg in &auto_segments {
        eprintln!(
            "  {}ms -- {}ms speaker_{}",
            seg.start_ms, seg.end_ms, seg.speaker
        );
    }
    eprintln!("hinted segments ({}):", hinted_segments.len());
    for seg in &hinted_segments {
        eprintln!(
            "  {}ms -- {}ms speaker_{}",
            seg.start_ms, seg.end_ms, seg.speaker
        );
    }

    assert_two_speaker_separation("auto", &auto_segments, a_end_ms, b_start_ms, total_ms);
    assert_two_speaker_separation("hinted", &hinted_segments, a_end_ms, b_start_ms, total_ms);

    let hinted_speakers: BTreeSet<u32> = hinted_segments.iter().map(|s| s.speaker).collect();
    assert_eq!(
        hinted_speakers.len(),
        2,
        "hinted diarization expected 2 speakers, got {hinted_speakers:?}"
    );

    let aba_b_end_ms = b_start_ms + (samples_b.len() as u64 * 1_000) / u64::from(rate_a);
    let aba_a2_start_ms = aba_b_end_ms + SILENCE_GAP_MS;
    let mut aba = Vec::with_capacity(combined.len() + silence_samples + samples_a.len());
    aba.extend_from_slice(&combined);
    aba.resize(combined.len() + silence_samples, 0.0);
    aba.extend_from_slice(&samples_a);
    let aba_total_ms = (aba.len() as u64 * 1_000) / u64::from(rate_a);

    let aba_segments = diarizer
        .diarize(
            &aba,
            rate_a,
            DiarizationOptions::new().with_speaker_count_hint(2),
        )
        .expect("A-B-A diarization");
    let aba_speakers: BTreeSet<u32> = aba_segments.iter().map(|s| s.speaker).collect();
    assert_eq!(
        aba_speakers.len(),
        2,
        "A-B-A hinted diarization expected 2 speakers, got {aba_speakers:?}"
    );
    assert_aba_separation(
        &aba_segments,
        a_end_ms,
        b_start_ms,
        aba_b_end_ms,
        aba_a2_start_ms,
        aba_total_ms,
    );

    let empty = diarizer
        .diarize(&[], rate_a, DiarizationOptions::new())
        .expect("empty audio must succeed");
    assert!(empty.is_empty());

    let bad_rate = diarizer
        .diarize(&combined, rate_a / 2, DiarizationOptions::new())
        .expect_err("wrong sample rate must fail");
    assert_eq!(bad_rate.kind, ErrorKind::Validation);

    let bad_hint = diarizer
        .diarize(
            &combined,
            rate_a,
            DiarizationOptions::new().with_speaker_count_hint(0),
        )
        .expect_err("zero speaker count hint must fail");
    assert_eq!(bad_hint.kind, ErrorKind::Validation);
}
