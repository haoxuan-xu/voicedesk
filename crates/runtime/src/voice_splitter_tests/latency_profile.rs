use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use asr_local::{
    LocalAsrEngine, ModelBackend, RecognitionTuning, built_in_backend_specs, built_in_backends,
};
use audio::{AudioConfig, FrameScorer, NeuralSpeechScorer, VoiceDetector, loudness};
use dictation_api::{AsrEngine, ModelStore};
use dictation_types::{AsrOptions, AudioChunk, Languages, ModelId};
use engine_worker::{WorkerCommand, isolated_backends_for};
use model_store::{LocalModelStore, ModelCatalog, ModelsConfig};

use super::latency::{ENV_LANGUAGES, ENV_MODEL_ID, ENV_MODELS_DIR, ENV_WAVS, ENV_WORKER_BIN};
use super::quiet::{read_wav_mono, require_env};
use crate::clock::SystemClock;

pub(super) fn collect_wav_paths(raw: &str) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for entry in env::split_paths(raw) {
        if entry.as_os_str().is_empty() {
            continue;
        }
        if entry.is_dir() {
            let mut dir_wavs: Vec<PathBuf> = fs::read_dir(&entry)
                .unwrap_or_else(|err| panic!("failed to read WAV dir '{}': {err}", entry.display()))
                .filter_map(|item| item.ok().map(|e| e.path()))
                .filter(|path| {
                    path.extension()
                        .and_then(|ext| ext.to_str())
                        .is_some_and(|ext| ext.eq_ignore_ascii_case("wav"))
                })
                .collect();
            dir_wavs.sort();
            paths.extend(dir_wavs);
        } else {
            paths.push(entry);
        }
    }
    assert!(!paths.is_empty(), "{ENV_WAVS} resolved to no WAV files");
    paths
}

pub(super) fn build_real_engine(
    model_id: &ModelId,
    models_dir: PathBuf,
    worker_bin: Option<PathBuf>,
) -> (Arc<LocalAsrEngine>, f64) {
    let catalog_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../model-catalog.json");
    let catalog = ModelCatalog::load(&catalog_path).expect("shipped catalog loads");
    let descriptor = catalog
        .get(model_id)
        .unwrap_or_else(|| panic!("model '{model_id}' not found in shipped catalog"))
        .clone();
    let backend: Arc<dyn ModelBackend> = match worker_bin {
        Some(path) => {
            let mut commands = BTreeMap::new();
            commands.insert(descriptor.engine.clone(), WorkerCommand::new(path));
            isolated_backends_for(built_in_backend_specs(), &commands)
                .into_iter()
                .find(|entry| entry.engine_id() == descriptor.engine)
                .unwrap_or_else(|| panic!("no worker spec for engine '{}'", descriptor.engine))
        }
        None => built_in_backends()
            .into_iter()
            .find(|entry| entry.engine_id() == descriptor.engine)
            .unwrap_or_else(|| {
                panic!(
                    "engine '{}' is not compiled into this test binary; enable its cargo feature",
                    descriptor.engine
                )
            }),
    };
    let store: Arc<dyn ModelStore> = Arc::new(
        LocalModelStore::new(
            catalog,
            models_dir,
            &ModelsConfig::bundled()
                .expect("bundled models config")
                .download,
            Vec::new(),
        )
        .expect("open local model store"),
    );
    let tuning = RecognitionTuning::bundled().expect("bundled recognition tuning");
    let engine = Arc::new(
        LocalAsrEngine::new(
            backend,
            store,
            Arc::new(SystemClock::new()),
            descriptor,
            tuning,
        )
        .expect("build local ASR engine"),
    );
    let load_start = Instant::now();
    engine.load().expect("preload real ASR engine");
    let load_ms = load_start.elapsed().as_secs_f64() * 1_000.0;
    (engine, load_ms)
}

pub(super) fn median(values: &[f64]) -> f64 {
    assert!(!values.is_empty());
    let mut sorted = values.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let mid = sorted.len() / 2;
    if sorted.len() % 2 == 1 {
        sorted[mid]
    } else {
        (sorted[mid - 1] + sorted[mid]) / 2.0
    }
}

#[test]
#[ignore = "requires local ASR model and real WAV recordings (set VOICEDECK_LAT_MODEL_ID, VOICEDECK_LAT_MODELS_DIR, VOICEDECK_LAT_WAVS, VOICEDECK_LAT_LANGUAGES; optional VOICEDECK_LAT_WORKER_BIN)"]
fn real_model_inference_latency_profile() {
    let model_id = ModelId::new(require_env(ENV_MODEL_ID));
    let models_dir = PathBuf::from(require_env(ENV_MODELS_DIR));
    let wav_paths = collect_wav_paths(&require_env(ENV_WAVS));
    let lang_specs: Vec<Languages> = require_env(ENV_LANGUAGES)
        .split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|raw| {
            Languages::parse(raw).unwrap_or_else(|err| panic!("invalid language '{raw}': {err}"))
        })
        .collect();
    assert!(
        !lang_specs.is_empty(),
        "{ENV_LANGUAGES} contained no language sets"
    );
    let worker_bin = env::var(ENV_WORKER_BIN)
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);

    let audio_config = AudioConfig::bundled().expect("bundled audio config");
    let mut padded = VoiceDetector::new(
        audio_config.voice_detection.clone(),
        NeuralSpeechScorer::new(),
        audio_config.resampling.clone(),
    )
    .expect("padded detector");
    let mut unpadded_cfg = audio_config.voice_detection.clone();
    unpadded_cfg.pad_ms = 0;
    let mut unpadded = VoiceDetector::new(
        unpadded_cfg,
        NeuralSpeechScorer::new(),
        audio_config.resampling.clone(),
    )
    .expect("unpadded detector");

    eprintln!("=== Recording VAD Span Structure ===");
    let mut longest_samples = Vec::new();
    let mut longest_rate = 16_000u32;
    for wav_path in &wav_paths {
        let name = wav_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("unknown");
        let (samples, rate) = read_wav_mono(wav_path);
        let dur_s = samples.len() as f64 / f64::from(rate);
        if samples.len() > longest_samples.len() {
            longest_samples = samples.clone();
            longest_rate = rate;
        }
        let chunk = AudioChunk::new(samples, rate, 1);
        let t0 = Instant::now();
        let u_spans = unpadded.detect(&chunk).expect("unpadded detect");
        let u_ms = t0.elapsed().as_secs_f64() * 1_000.0;
        let t1 = Instant::now();
        let p_spans = padded.detect(&chunk).expect("padded detect");
        let p_ms = t1.elapsed().as_secs_f64() * 1_000.0;
        let tail_silence_s = u_spans
            .last()
            .map_or(dur_s, |s| (dur_s - s.end_ms() as f64 / 1_000.0).max(0.0));
        eprintln!(
            "  {name} ({dur_s:.2}s): unpadded_spans={} ({u_ms:.2}ms) padded_spans={} ({p_ms:.2}ms) tail_silence={tail_silence_s:.2}s",
            u_spans.len(),
            p_spans.len()
        );
        for (idx, span) in u_spans.iter().enumerate() {
            let gap_before = if idx == 0 {
                span.start_ms() as f64 / 1_000.0
            } else {
                (span.start_ms().saturating_sub(u_spans[idx - 1].end_ms())) as f64 / 1_000.0
            };
            eprintln!(
                "    unpadded[{idx}]: {:.2}s..{:.2}s (dur={:.2}s, gap_before={gap_before:.2}s)",
                span.start_ms() as f64 / 1_000.0,
                span.end_ms() as f64 / 1_000.0,
                span.duration_ms() as f64 / 1_000.0,
            );
        }
    }

    let (engine, load_ms) = build_real_engine(&model_id, models_dir, worker_bin.clone());
    let tuning = RecognitionTuning::bundled().expect("bundled tuning");
    eprintln!(
        "\n=== Inference Latency Profile: model={model_id}, worker={}, threads={}, load_ms={load_ms:.1} ===",
        worker_bin.is_some(),
        tuning.threads()
    );
    let durations_secs = [1usize, 2, 3, 5, 8, 10, 15, 20, 25, 30];
    for lang in &lang_specs {
        eprintln!("  -- languages = {lang} --");
        for &secs in &durations_secs {
            let frames = (secs * longest_rate as usize).min(longest_samples.len());
            let slice = &longest_samples[..frames];
            let mut times = Vec::new();
            let mut chars = 0usize;
            let mut err_msg: Option<String> = None;
            for _ in 0..3 {
                let t = Instant::now();
                match engine.transcribe(slice, AsrOptions::new(lang.clone())) {
                    Ok(res) => {
                        times.push(t.elapsed().as_secs_f64() * 1_000.0);
                        chars = res.raw_text.chars().count();
                    }
                    Err(err) => {
                        err_msg = Some(err.message);
                        break;
                    }
                }
            }
            if let Some(msg) = err_msg {
                eprintln!("    audio={secs:2}s: ERROR ({msg})");
            } else {
                let med = median(&times);
                let rtf = (med / 1_000.0) / (frames as f64 / f64::from(longest_rate));
                eprintln!(
                    "    audio={secs:2}s: median={med:7.1}ms (runs={:.1}/{:.1}/{:.1}) RTF={rtf:.3} chars={chars}",
                    times[0], times[1], times[2]
                );
            }
        }
    }
}

#[test]
#[ignore = "requires local ASR model, compiled engine-worker binary, and real WAV recordings (set VOICEDECK_LAT_MODEL_ID, VOICEDECK_LAT_MODELS_DIR, VOICEDECK_LAT_WAVS, VOICEDECK_LAT_LANGUAGES, VOICEDECK_LAT_WORKER_BIN)"]
fn real_vad_hangover_and_worker_ipc_check() {
    let model_id = ModelId::new(require_env(ENV_MODEL_ID));
    let models_dir = PathBuf::from(require_env(ENV_MODELS_DIR));
    let wav_paths = collect_wav_paths(&require_env(ENV_WAVS));
    let lang = Languages::parse(&require_env(ENV_LANGUAGES))
        .unwrap_or_else(|err| panic!("invalid {ENV_LANGUAGES}: {err}"));
    let worker_bin = PathBuf::from(require_env(ENV_WORKER_BIN));

    let mut scorer = NeuralSpeechScorer::new();
    let frame_len = scorer.frame_len();
    for wav_path in &wav_paths {
        let name = wav_path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let windows: &[(f64, f64)] = if name.ends_with("dictation-37.wav") {
            &[(4.15, 4.85), (7.15, 7.85)]
        } else if name.ends_with("dictation-28.wav") {
            &[(16.35, 16.95), (20.05, 20.70)]
        } else {
            continue;
        };
        let (samples, rate) = read_wav_mono(wav_path);
        scorer.reset();
        let mut frame = vec![0.0f32; frame_len];
        let mut scores = Vec::new();
        for piece in samples.chunks(frame_len) {
            frame.fill(0.0);
            frame[..piece.len()].copy_from_slice(piece);
            let s = scorer.score(&frame).expect("score frame");
            scores.push((loudness(piece), s));
        }
        eprintln!("=== NeuralSpeechScorer frame trace: {name} (frame=16ms) ===");
        for &(t0, t1) in windows {
            eprintln!("  window {t0:.2}s..{t1:.2}s:");
            let mut below_035_ms = 0usize;
            for (idx, &(rms, score)) in scores.iter().enumerate() {
                let t = (idx * frame_len) as f64 / f64::from(rate);
                if t >= t0 && t <= t1 {
                    if score < 0.35 {
                        below_035_ms += 16;
                    }
                    eprintln!("    t={t:5.2}s rms={rms:.4} score={score:.3}");
                }
            }
            eprintln!("    total frames < 0.35 in window: {below_035_ms}ms");
        }
    }

    let first_wav = wav_paths
        .iter()
        .find(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.ends_with("dictation-37.wav"))
        })
        .unwrap_or(&wav_paths[0]);
    let (samples, rate) = read_wav_mono(first_wav);
    let (direct, direct_load) = build_real_engine(&model_id, models_dir.clone(), None);
    let (worker, worker_load) = build_real_engine(&model_id, models_dir, Some(worker_bin));
    eprintln!("\n=== Direct vs Engine-Worker IPC Overhead ===");
    eprintln!("  load_ms: direct={direct_load:.1}ms, worker={worker_load:.1}ms");
    for &secs in &[3usize, 5, 10] {
        let slice = &samples[..(secs * rate as usize).min(samples.len())];
        let mut d_times = Vec::new();
        let mut w_times = Vec::new();
        for _ in 0..3 {
            let td = Instant::now();
            let _ = direct
                .transcribe(slice, AsrOptions::new(lang.clone()))
                .expect("direct");
            d_times.push(td.elapsed().as_secs_f64() * 1_000.0);
            let tw = Instant::now();
            let _ = worker
                .transcribe(slice, AsrOptions::new(lang.clone()))
                .expect("worker");
            w_times.push(tw.elapsed().as_secs_f64() * 1_000.0);
        }
        eprintln!(
            "  audio={secs:2}s: direct_med={:.1}ms ({:.1}/{:.1}/{:.1}) | worker_med={:.1}ms ({:.1}/{:.1}/{:.1}) | diff={:+.1}ms",
            median(&d_times),
            d_times[0],
            d_times[1],
            d_times[2],
            median(&w_times),
            w_times[0],
            w_times[1],
            w_times[2],
            median(&w_times) - median(&d_times),
        );
    }
}
