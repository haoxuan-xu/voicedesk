#![cfg(feature = "sherpa-onnx")]

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use asr_local::sherpa_onnx::SherpaOnnxBackend;
use asr_local::{BackendSpec, ModelBackend, RecognitionTuning, SpeechModel};
use dictation_types::{
    AsrOptions, CancelToken, Languages, ModelDescriptor, ModelId, Term, TermId, TermKind,
    TermSource,
};
use model_store::ModelCatalog;

const ENV_MODEL_DIR: &str = "VOICEDECK_SHERPA_MODEL_DIR";
const ENV_TEST_WAVS: &str = "VOICEDECK_SHERPA_TEST_WAVS";
const ENV_LANGUAGES: &str = "VOICEDECK_SHERPA_LANGUAGES";
const ENV_HOTWORDS: &str = "VOICEDECK_SHERPA_HOTWORDS";
const ENV_MODEL_ID: &str = "VOICEDECK_SHERPA_MODEL_ID";

fn catalog_entry(model_id: &str) -> ModelDescriptor {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../model-catalog.json");
    let catalog = ModelCatalog::load(&path).expect("the shipped catalog is valid");
    let id = ModelId::new(model_id);
    let entry = catalog
        .get(&id)
        .unwrap_or_else(|| panic!("model '{model_id}' not found in shipped catalog"))
        .clone();
    assert_eq!(
        entry.engine,
        SherpaOnnxBackend::new().engine_id(),
        "model '{model_id}' does not use the sherpa-onnx backend"
    );
    entry
}

fn require_env(name: &str) -> String {
    env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| panic!("{name} must be set to run this real-model test"))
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

struct HallucinationCheck<'a> {
    loaded: &'a dyn SpeechModel,
    baseline_opts: &'a AsrOptions,
    hotword_opts: &'a AsrOptions,
    hotword_list: &'a [String],
    cancel: &'a CancelToken,
    hallucinations: Vec<String>,
}

impl HallucinationCheck<'_> {
    fn run_slice(&mut self, label: &str, samples: &[f32], sample_rate_hz: u32) {
        let t0 = Instant::now();
        let without_hw = self
            .loaded
            .recognise(samples, sample_rate_hz, self.baseline_opts, self.cancel)
            .expect("baseline recognition");
        let ms_without = t0.elapsed().as_secs_f64() * 1000.0;

        let t1 = Instant::now();
        let with_hw = self
            .loaded
            .recognise(samples, sample_rate_hz, self.hotword_opts, self.cancel)
            .expect("hotword recognition");
        let ms_with = t1.elapsed().as_secs_f64() * 1000.0;

        eprintln!("=== {label} ===");
        eprintln!("  without hotwords ({ms_without:.1}ms): {without_hw}");
        eprintln!("  with    hotwords ({ms_with:.1}ms): {with_hw}");

        for word in self.hotword_list {
            let baseline_count = without_hw.matches(word.as_str()).count();
            let hotword_count = with_hw.matches(word.as_str()).count();
            if baseline_count == 0 && hotword_count > 0 {
                self.hallucinations.push(format!(
                    "{label}: unspoken term '{word}' appeared {hotword_count} time(s) with \
                     hotwords (baseline='{without_hw}', with_hotwords='{with_hw}')"
                ));
            }
        }
    }
}

#[test]
#[ignore = "requires local sherpa-onnx model and WAV files (set VOICEDECK_SHERPA_MODEL_ID, VOICEDECK_SHERPA_MODEL_DIR, VOICEDECK_SHERPA_TEST_WAVS, VOICEDECK_SHERPA_LANGUAGES, VOICEDECK_SHERPA_HOTWORDS)"]
fn real_model_hotwords_do_not_hallucinate_unspoken_terms() {
    let model_id = require_env(ENV_MODEL_ID);
    let model_dir = PathBuf::from(require_env(ENV_MODEL_DIR));
    let wav_paths: Vec<PathBuf> = env::split_paths(&require_env(ENV_TEST_WAVS))
        .filter(|path| !path.as_os_str().is_empty())
        .collect();
    assert!(!wav_paths.is_empty(), "{ENV_TEST_WAVS} contained no paths");

    let languages = Languages::parse(&require_env(ENV_LANGUAGES))
        .unwrap_or_else(|err| panic!("invalid {ENV_LANGUAGES}: {err}"));
    let hotword_list: Vec<String> = require_env(ENV_HOTWORDS)
        .split(',')
        .map(|item| item.trim().to_owned())
        .filter(|item| !item.is_empty())
        .collect();
    assert!(
        !hotword_list.is_empty(),
        "{ENV_HOTWORDS} contained no hotwords"
    );

    let entry = catalog_entry(&model_id);
    let tuning = RecognitionTuning::bundled().expect("bundled config loads");
    let cancel = CancelToken::new();

    let load_start = Instant::now();
    let loaded = SherpaOnnxBackend::new()
        .load(&entry, &model_dir, &tuning, &cancel)
        .expect("load real sherpa-onnx model");
    eprintln!(
        "loaded {model_id} in {:.1}ms",
        load_start.elapsed().as_secs_f64() * 1000.0
    );

    let baseline_opts = AsrOptions::new(languages.clone());
    let mut hotword_opts = AsrOptions::new(languages);
    for (index, word) in hotword_list.iter().enumerate() {
        for (tag, source) in [
            ("learned", TermSource::Learned),
            ("manual", TermSource::Manual),
        ] {
            hotword_opts.hotwords.push(
                Term::new(
                    TermId::new(format!("hw-{tag}-{index}")),
                    word,
                    TermKind::Word,
                    None,
                )
                .expect("valid hotword term")
                .with_source(source),
            );
        }
    }

    let mut check = HallucinationCheck {
        loaded: loaded.as_ref(),
        baseline_opts: &baseline_opts,
        hotword_opts: &hotword_opts,
        hotword_list: &hotword_list,
        cancel: &cancel,
        hallucinations: Vec::new(),
    };

    for wav_path in &wav_paths {
        let (samples, sample_rate_hz) = read_wav_mono(wav_path);
        let name = wav_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("unknown");

        check.run_slice(&format!("{name} [full]"), &samples, sample_rate_hz);

        for tail_ms in [500u64, 800, 1000] {
            let tail_frames = (u64::from(sample_rate_hz) * tail_ms / 1000) as usize;
            if samples.len() > tail_frames {
                let tail = &samples[samples.len() - tail_frames..];
                check.run_slice(&format!("{name} [tail {tail_ms}ms]"), tail, sample_rate_hz);
            }
        }
    }

    assert!(
        check.hallucinations.is_empty(),
        "hotwords caused hallucinated terms:\n{}",
        check.hallucinations.join("\n")
    );
}

#[test]
#[ignore = "requires local model files and WAV files (set VOICEDECK_SHERPA_MODEL_ID, VOICEDECK_SHERPA_MODEL_DIR, VOICEDECK_SHERPA_TEST_WAVS, VOICEDECK_SHERPA_LANGUAGES)"]
fn real_catalog_model_transcribes_wav_files() {
    let model_id = require_env(ENV_MODEL_ID);
    let model_dir = PathBuf::from(require_env(ENV_MODEL_DIR));
    let wav_paths: Vec<PathBuf> = env::split_paths(&require_env(ENV_TEST_WAVS))
        .filter(|path| !path.as_os_str().is_empty())
        .collect();
    assert!(!wav_paths.is_empty(), "{ENV_TEST_WAVS} contained no paths");

    let languages = Languages::parse(&require_env(ENV_LANGUAGES))
        .unwrap_or_else(|err| panic!("invalid {ENV_LANGUAGES}: {err}"));

    let entry = catalog_entry(&model_id);
    let tuning = RecognitionTuning::bundled().expect("bundled config loads");
    let cancel = CancelToken::new();

    let load_start = Instant::now();
    let loaded = SherpaOnnxBackend::new()
        .load(&entry, &model_dir, &tuning, &cancel)
        .expect("load real offline model");
    eprintln!(
        "loaded {model_id} in {:.1}ms",
        load_start.elapsed().as_secs_f64() * 1000.0
    );

    let opts = AsrOptions::new(languages);
    for wav_path in &wav_paths {
        let (samples, sample_rate_hz) = read_wav_mono(wav_path);
        let name = wav_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("unknown");

        let started = Instant::now();
        let text = loaded
            .recognise(&samples, sample_rate_hz, &opts, &cancel)
            .unwrap_or_else(|err| panic!("{model_id} failed on {name}: {err}"));
        let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
        eprintln!("[{model_id}] {name} ({elapsed_ms:.1}ms): {text}");
        assert!(
            !text.trim().is_empty(),
            "{model_id} produced an empty transcript for {name}"
        );
    }
}
