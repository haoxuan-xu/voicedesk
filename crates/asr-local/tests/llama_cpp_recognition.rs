#![cfg(feature = "llama-cpp")]

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use asr_local::llama_cpp::LlamaCppBackend;
use asr_local::{BackendSpec, ModelBackend, RecognitionTuning};
use dictation_types::{AsrOptions, CancelToken, ErrorKind, Languages, ModelDescriptor};
use model_store::ModelCatalog;

const ENV_MODEL_DIR: &str = "VOICEDECK_LLAMA_MODEL_DIR";
const ENV_TEST_WAV: &str = "VOICEDECK_LLAMA_TEST_WAV";
const ENV_PROVIDER: &str = "VOICEDECK_LLAMA_EXECUTION_PROVIDER";
const ENV_EXPECTED: &str = "VOICEDECK_LLAMA_EXPECTED_SUBSTRING";

fn shipped_entry() -> ModelDescriptor {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../model-catalog.json");
    let catalog = ModelCatalog::load(&path).expect("the shipped catalog is valid");
    catalog
        .entries()
        .iter()
        .find(|entry| entry.engine == LlamaCppBackend::new().engine_id())
        .expect("the shipped catalog has a llama-cpp model")
        .clone()
}

fn tuning_with_provider(provider: &str) -> RecognitionTuning {
    let mut tuning = RecognitionTuning::bundled().expect("bundled config loads");
    tuning.execution_providers.insert(
        LlamaCppBackend::new().engine_id().into_inner(),
        provider.to_owned(),
    );
    tuning
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = env::temp_dir().join(format!(
        "voicedeck-llama-cpp-test-{tag}-{}",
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

#[test]
fn cancelled_load_stops_before_reading_files() {
    let entry = shipped_entry();
    let dir = temp_dir("cancelled");
    let cancel = CancelToken::new();
    cancel.cancel();

    let err = LlamaCppBackend::new()
        .load(&entry, &dir, &tuning_with_provider("cpu"), &cancel)
        .err()
        .expect("cancelled load must fail");
    assert_eq!(err.kind, ErrorKind::Cancelled, "{err}");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn missing_model_files_fail_as_model_error() {
    let entry = shipped_entry();
    let dir = temp_dir("missing-files");

    let err = LlamaCppBackend::new()
        .load(
            &entry,
            &dir,
            &tuning_with_provider("cpu"),
            &CancelToken::new(),
        )
        .err()
        .expect("missing files must fail");
    assert_eq!(err.kind, ErrorKind::ModelStore, "{err}");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn missing_engine_execution_provider_fails_as_validation_error() {
    let entry = shipped_entry();
    let dir = temp_dir("missing-provider");
    for (_, relative) in &entry.named_paths {
        fs::write(dir.join(relative), b"placeholder").expect("write placeholder");
    }
    let mut tuning = RecognitionTuning::bundled().expect("bundled config loads");
    let engine_id = LlamaCppBackend::new().engine_id();
    tuning.execution_providers.remove(engine_id.as_str());

    let err = LlamaCppBackend::new()
        .load(&entry, &dir, &tuning, &CancelToken::new())
        .err()
        .expect("missing execution provider must fail");
    assert_eq!(err.kind, ErrorKind::Validation, "{err}");
    assert!(err.message.contains(engine_id.as_str()), "{err}");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn unknown_execution_provider_is_refused() {
    let entry = shipped_entry();
    let dir = temp_dir("bad-provider");
    for (_, relative) in &entry.named_paths {
        fs::write(dir.join(relative), b"placeholder").expect("write placeholder");
    }

    let err = LlamaCppBackend::new()
        .load(
            &entry,
            &dir,
            &tuning_with_provider("no-such-compute-device"),
            &CancelToken::new(),
        )
        .err()
        .expect("unknown execution provider must fail");
    assert_eq!(err.kind, ErrorKind::Unsupported, "{err}");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
#[ignore = "requires local llama-cpp model and WAV recording (set VOICEDECK_LLAMA_MODEL_DIR and VOICEDECK_LLAMA_TEST_WAV)"]
fn real_model_recognises_audio_when_env_is_set() {
    let model_dir = env::var(ENV_MODEL_DIR).unwrap_or_else(|_| {
        panic!("{ENV_MODEL_DIR} must be set to run real llama-cpp recognition test")
    });
    let wav_path = env::var(ENV_TEST_WAV).unwrap_or_else(|_| {
        panic!("{ENV_TEST_WAV} must be set to run real llama-cpp recognition test")
    });

    let model_dir = PathBuf::from(model_dir);
    let wav_path = PathBuf::from(wav_path);
    let provider = env::var(ENV_PROVIDER).unwrap_or_else(|_| {
        if cfg!(target_os = "macos") {
            "metal".to_owned()
        } else {
            "cpu".to_owned()
        }
    });

    let entry = shipped_entry();
    let tuning = tuning_with_provider(&provider);
    let cancel = CancelToken::new();

    let load_start = Instant::now();
    let loaded = LlamaCppBackend::new()
        .load(&entry, &model_dir, &tuning, &cancel)
        .expect("load real llama-cpp model");
    let load_ms = load_start.elapsed().as_secs_f64() * 1000.0;

    let (samples, sample_rate_hz) = read_wav_mono(&wav_path);

    let multi_opts = AsrOptions::new(Languages::parse("zh+en").expect("valid languages"));
    let multi_start = Instant::now();
    let multi_text = loaded
        .recognise(&samples, sample_rate_hz, &multi_opts, &cancel)
        .expect("recognise with auto language detection");
    let multi_ms = multi_start.elapsed().as_secs_f64() * 1000.0;

    let single_opts = AsrOptions::new(Languages::parse("zh").expect("valid language"));
    let single_start = Instant::now();
    let single_text = loaded
        .recognise(&samples, sample_rate_hz, &single_opts, &cancel)
        .expect("recognise with single-language hint");
    let single_ms = single_start.elapsed().as_secs_f64() * 1000.0;

    eprintln!(
        "llama-cpp real model ({provider}): load={load_ms:.1}ms multi={multi_ms:.1}ms single={single_ms:.1}ms"
    );
    eprintln!("multi-language output:  {multi_text}");
    eprintln!("single-language output: {single_text}");

    assert!(!multi_text.is_empty(), "multi-language output was empty");
    assert!(!single_text.is_empty(), "single-language output was empty");
    assert!(!multi_text.contains("<asr_text>"), "{multi_text}");
    assert!(!single_text.contains("<asr_text>"), "{single_text}");

    if let Ok(expected) = env::var(ENV_EXPECTED) {
        assert!(
            multi_text.contains(&expected),
            "expected '{expected}' in multi-language output '{multi_text}'"
        );
        assert!(
            single_text.contains(&expected),
            "expected '{expected}' in single-language output '{single_text}'"
        );
    }

    let empty_text = loaded
        .recognise(&[], sample_rate_hz, &multi_opts, &cancel)
        .expect("recognise empty samples");
    assert!(empty_text.is_empty(), "{empty_text:?}");

    let silence = vec![0.0_f32; sample_rate_hz as usize];
    let silence_start = Instant::now();
    let silence_multi = loaded
        .recognise(&silence, sample_rate_hz, &multi_opts, &cancel)
        .expect("recognise silence without hint");
    let silence_ms = silence_start.elapsed().as_secs_f64() * 1000.0;
    eprintln!("silence multi ({silence_ms:.1}ms): {silence_multi:?}");
    assert!(
        silence_multi.is_empty(),
        "expected empty output for silence, got {silence_multi:?}"
    );

    let wrong_rate_err = loaded
        .recognise(&samples, sample_rate_hz / 2, &single_opts, &cancel)
        .expect_err("wrong sample rate must fail");
    assert_eq!(wrong_rate_err.kind, ErrorKind::Validation);

    let cancelled = CancelToken::new();
    cancelled.cancel();
    let cancel_err = loaded
        .recognise(&samples, sample_rate_hz, &single_opts, &cancelled)
        .expect_err("cancelled recognition must fail");
    assert_eq!(cancel_err.kind, ErrorKind::Cancelled);
}
