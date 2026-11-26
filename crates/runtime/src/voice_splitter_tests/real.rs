use std::env;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use asr_local::{LocalAsrEngine, RecognitionTuning, built_in_backends};
use audio::{AudioConfig, loudness};
use dictation_api::{AsrEngine, Clock, ModelStore};
use dictation_types::{
    AsrOptions, AudioCaptureConfig, AudioChunk, InsertMethod, Languages, ModelId, OutputTiming,
};
use model_store::{LocalModelStore, ModelCatalog, ModelsConfig};
use pipeline::{
    ContinuationTuning, DictationPipeline, DictationRequest, PartialTuning, PipelineDeps,
    SpeechSplitter,
};

use super::super::VoiceSplitter;
use super::quiet::{
    ENV_TEST_WAVS, QuietAsrCheck, QuietDetectors, content_char_count, read_wav_mono, require_env,
};
use super::{InspectingAsrEngine, PacedAudioSource, RecordingInjector, peak_250ms_rms};
use crate::RuntimeConfig;

const ENV_MODEL_ID: &str = "VOICEDECK_VAD_MODEL_ID";
const ENV_MODELS_DIR: &str = "VOICEDECK_VAD_MODELS_DIR";
const ENV_LANGUAGES: &str = "VOICEDECK_VAD_LANGUAGES";

struct RealClock;

impl Clock for RealClock {
    fn now_ms(&self) -> u64 {
        1_000_000
    }

    fn monotonic_ms(&self) -> u64 {
        1_000_000
    }
}

#[test]
#[ignore = "requires local ASR model and real WAV recordings (set VOICEDECK_VAD_MODEL_ID, VOICEDECK_VAD_MODELS_DIR, VOICEDECK_VAD_TEST_WAVS, VOICEDECK_VAD_LANGUAGES)"]
fn real_recordings_reproduce_recorder_and_voice_splitter_flow() {
    let model_id = ModelId::new(require_env(ENV_MODEL_ID));
    let models_dir = PathBuf::from(require_env(ENV_MODELS_DIR));
    let wav_paths: Vec<PathBuf> = env::split_paths(&require_env(ENV_TEST_WAVS))
        .filter(|path| !path.as_os_str().is_empty())
        .collect();
    assert!(!wav_paths.is_empty(), "{ENV_TEST_WAVS} contained no paths");
    let languages = Languages::parse(&require_env(ENV_LANGUAGES))
        .unwrap_or_else(|err| panic!("invalid {ENV_LANGUAGES}: {err}"));

    let catalog_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../model-catalog.json");
    let catalog = ModelCatalog::load(&catalog_path).expect("shipped catalog loads");
    let descriptor = catalog
        .get(&model_id)
        .unwrap_or_else(|| panic!("model '{model_id}' not found in shipped catalog"))
        .clone();
    let backend = built_in_backends()
        .into_iter()
        .find(|backend| backend.engine_id() == descriptor.engine)
        .unwrap_or_else(|| {
            panic!(
                "engine '{}' is not compiled into this test binary; run with --workspace --all-features",
                descriptor.engine
            )
        });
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
    let real_engine = Arc::new(
        LocalAsrEngine::new(
            backend,
            store,
            Arc::new(RealClock),
            descriptor,
            RecognitionTuning::bundled().expect("bundled recognition tuning"),
        )
        .expect("build local ASR engine"),
    );
    real_engine.load().expect("preload real ASR engine");

    let audio_config = AudioConfig::bundled().expect("bundled audio config");
    let runtime_config = RuntimeConfig::bundled().expect("bundled runtime config");
    let max_secs = real_engine.capabilities().max_duration_secs;
    let mut detectors = QuietDetectors::new(&audio_config);
    let mut failures = Vec::new();

    for wav_path in &wav_paths {
        let name = wav_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("unknown");
        let (samples, sample_rate_hz) = read_wav_mono(wav_path);
        let duration_s = samples.len() as f32 / sample_rate_hz as f32;
        let full_chunk = AudioChunk::new(samples.clone(), sample_rate_hz, 1);

        let spans = detectors.padded.detect(&full_chunk).expect("detect spans");
        let unpadded_spans = detectors
            .unpadded
            .detect(&full_chunk)
            .expect("detect unpadded spans");
        eprintln!("\n================ {name} ({duration_s:.2}s) ================");
        for (i, span) in spans.iter().enumerate() {
            let slice = &samples[span.start_frame..span.end_frame];
            let peak = peak_250ms_rms(slice, sample_rate_hz);
            eprintln!(
                "  span[{i}]: {:.2}s..{:.2}s ({:.2}s) rms={:.5} peak250ms={:.5}",
                span.start_ms() as f32 / 1000.0,
                span.end_ms() as f32 / 1000.0,
                span.duration_ms() as f32 / 1000.0,
                loudness(slice),
                peak,
            );
            if peak < 0.005 {
                failures.push(format!(
                    "{name}: VoiceDetector span[{i}] ({:.2}s..{:.2}s, peak250ms={peak:.5}) is pure noise",
                    span.start_ms() as f32 / 1000.0,
                    span.end_ms() as f32 / 1000.0,
                ));
            }
        }

        let baseline = real_engine
            .transcribe(&samples, AsrOptions::new(languages.clone()))
            .expect("baseline whole-file recognition");
        eprintln!("  Baseline whole-file text: {}", baseline.raw_text);

        let splitter = Arc::new(
            VoiceSplitter::new(audio_config.clone(), max_secs, runtime_config.cutting())
                .expect("build VoiceSplitter"),
        );
        let done = Arc::new(Mutex::new(false));
        let samples_arc = Arc::new(samples.clone());
        let chunk_frames = (u64::from(runtime_config.capture_chunk_ms) * u64::from(sample_rate_hz)
            / 1_000) as usize;
        let source = Arc::new(PacedAudioSource {
            samples: Arc::clone(&samples_arc),
            sample_rate_hz,
            chunk_frames,
            chunk_interval: Duration::from_millis(u64::from(runtime_config.capture_chunk_ms)),
            done: Arc::clone(&done),
        });
        let calls = Arc::new(Mutex::new(Vec::new()));
        let inspecting = Arc::new(InspectingAsrEngine {
            inner: Arc::clone(&real_engine) as Arc<dyn AsrEngine>,
            full_audio: Arc::clone(&samples_arc),
            sample_rate_hz,
            calls: Arc::clone(&calls),
        });
        let mut pipeline = DictationPipeline::new(PipelineDeps {
            audio: source,
            splitter: Arc::clone(&splitter) as Arc<dyn SpeechSplitter>,
            engine: inspecting,
            injector: Arc::new(RecordingInjector),
            llm: None,
        });
        let request = DictationRequest {
            capture: AudioCaptureConfig {
                device_id: None,
                sample_rate_hz,
                frame_duration_ms: runtime_config.capture_chunk_ms,
                fall_back_to_default: true,
            },
            recognition: AsrOptions::new(languages.clone()),
            insert_method: InsertMethod::CopyOnly,
            output: OutputTiming::AtTheEnd,
            pause_check_ms: runtime_config.pause_check_ms,
            partial: PartialTuning {
                min_interval_ms: 100,
                poll_interval_ms: 50,
                ahead_interval_ms: 750,
            },
            continuation: ContinuationTuning { space_window_ms: 0 },
            fillers: None,
            chinese_script: None,
            terms: Vec::new(),
            correction: None,
            mode: None,
            keep_audio: false,
        };
        pipeline.start(request).expect("start pipeline");
        while !*done.lock().unwrap() {
            thread::sleep(Duration::from_millis(20));
        }
        thread::sleep(Duration::from_millis(50));
        let finish_started = Instant::now();
        let outcome = pipeline.finish().expect("finish pipeline");
        let finish_ms = finish_started.elapsed().as_secs_f64() * 1_000.0;

        let recorded_calls = calls.lock().unwrap().clone();
        let noise_calls = recorded_calls
            .iter()
            .filter(|call| call.peak_window_rms < 0.005)
            .count();
        eprintln!(
            "  Pipeline transcribe calls: {} (noise-only: {}), finish_to_text: {finish_ms:.1} ms",
            recorded_calls.len(),
            noise_calls
        );
        for call in &recorded_calls {
            let range_str = match call.range {
                Some((s, e)) => format!(
                    "{:.2}s..{:.2}s",
                    s as f32 / sample_rate_hz as f32,
                    e as f32 / sample_rate_hz as f32
                ),
                None => "unmatched".to_owned(),
            };
            eprintln!(
                "    call[{}]: {} ({:.2}s) rms={:.5} peak250ms={:.5} => {:?}",
                call.index,
                range_str,
                call.frames as f32 / sample_rate_hz as f32,
                call.rms,
                call.peak_window_rms,
                call.text,
            );
            if call.peak_window_rms < 0.005 {
                failures.push(format!(
                    "{name}: pipeline call[{}] ({range_str}, peak250ms={:.5}) was pure noise => {:?}",
                    call.index, call.peak_window_rms, call.text,
                ));
            }
        }
        let final_text = outcome.transcript.effective_text();
        eprintln!("  Pipeline final text     : {final_text}");
        let base_chars = content_char_count(&baseline.raw_text);
        let final_chars = content_char_count(final_text);
        assert!(
            base_chars > 0,
            "{name}: baseline recognition returned no content"
        );
        let min_chars = (base_chars * 85) / 100;
        let max_chars = (base_chars * 115).div_ceil(100);
        if final_chars < min_chars || final_chars > max_chars {
            failures.push(format!(
                "{name}: final text length {final_chars} drifted from baseline {base_chars} (expected {min_chars}..={max_chars}): baseline={:?}, final={:?}",
                baseline.raw_text, final_text
            ));
        }

        let tail = &samples[samples.len().saturating_sub(sample_rate_hz as usize / 2)..];
        let tail_peak = peak_250ms_rms(tail, sample_rate_hz);
        let tail_pieces = splitter
            .split(&AudioChunk::new(tail.to_vec(), sample_rate_hz, 1))
            .expect("split trailing noise");
        eprintln!(
            "  Trailing 500ms slice (rms={:.5}, peak250ms={:.5}) => {} piece(s)",
            loudness(tail),
            tail_peak,
            tail_pieces.len()
        );
        if tail_peak < 0.005 && !tail_pieces.is_empty() {
            failures.push(format!(
                "{name}: trailing 500ms noise slice (peak250ms={tail_peak:.5}) leaked through VoiceSplitter::split"
            ));
        }

        let asr_check = QuietAsrCheck {
            engine: real_engine.as_ref(),
            languages: &languages,
            base_chars,
            min_chars,
        };
        detectors.check_coverage(
            name,
            &full_chunk,
            &spans,
            &unpadded_spans,
            Some(&asr_check),
            &mut failures,
        );
    }

    assert!(
        failures.is_empty(),
        "real-recording VAD checks failed:\n{}",
        failures.join("\n")
    );
}
