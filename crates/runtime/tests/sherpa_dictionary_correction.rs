use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use asr_local::{LocalAsrEngine, RecognitionTuning, built_in_backends};
use dictation_api::{AsrEngine, AudioCaptureSession, AudioSource, Clock, ModelStore, TextInjector};
use dictation_types::{
    AppError, AppResult, AsrOptions, AudioCaptureConfig, AudioChunk, InputLevel, InsertMethod,
    InsertOutcome, Languages, ModelId, OutputTiming, Term, TermId, TermKind, TermSource,
};
use model_store::{LocalModelStore, ModelCatalog, ModelsConfig};
use pipeline::{
    ContinuationTuning, DictationPipeline, DictationRequest, PartialTuning, PipelineDeps,
    SpeechSplitter,
};

const ENV_MODEL_ID: &str = "VOICEDECK_SHERPA_MODEL_ID";
const ENV_MODELS_DIR: &str = "VOICEDECK_SHERPA_MODELS_DIR";
const ENV_CORRECTION_WAV: &str = "VOICEDECK_SHERPA_CORRECTION_WAV";
const ENV_LANGUAGES: &str = "VOICEDECK_SHERPA_LANGUAGES";
const ENV_MISHEARD: &str = "VOICEDECK_SHERPA_MISHEARD";
const ENV_CANONICAL: &str = "VOICEDECK_SHERPA_CANONICAL";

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

struct RealClock;

impl Clock for RealClock {
    fn now_ms(&self) -> u64 {
        1_000_000
    }

    fn monotonic_ms(&self) -> u64 {
        1_000_000
    }
}

struct SingleShotAudio {
    chunk: AudioChunk,
}

struct SingleShotSession {
    chunk: Option<AudioChunk>,
    active: bool,
}

impl AudioSource for SingleShotAudio {
    fn list_devices(&self) -> AppResult<Vec<dictation_types::AudioDevice>> {
        Ok(Vec::new())
    }

    fn start_capture(
        &self,
        _config: AudioCaptureConfig,
    ) -> AppResult<Box<dyn AudioCaptureSession>> {
        Ok(Box::new(SingleShotSession {
            chunk: Some(self.chunk.clone()),
            active: true,
        }))
    }
}

impl AudioCaptureSession for SingleShotSession {
    fn read_chunk(&mut self, _timeout: Duration) -> AppResult<Option<AudioChunk>> {
        Ok(self.chunk.take())
    }

    fn stop(&mut self) -> AppResult<AudioChunk> {
        self.active = false;
        Ok(self
            .chunk
            .take()
            .unwrap_or_else(|| AudioChunk::new(Vec::new(), 16_000, 1)))
    }

    fn cancel(&mut self) -> AppResult<()> {
        self.active = false;
        Ok(())
    }

    fn is_active(&self) -> bool {
        self.active
    }

    fn interruption(&self) -> Option<AppError> {
        None
    }

    fn dropouts(&self) -> u32 {
        0
    }

    fn level(&self) -> InputLevel {
        InputLevel::new()
    }
}

struct WholeChunkSplitter;

impl SpeechSplitter for WholeChunkSplitter {
    fn split(&self, recording: &AudioChunk) -> AppResult<Vec<AudioChunk>> {
        if recording.samples.is_empty() {
            Ok(Vec::new())
        } else {
            Ok(vec![recording.clone()])
        }
    }

    fn finished_until(&self, _pending: &AudioChunk) -> AppResult<Option<usize>> {
        Ok(None)
    }
}

struct RecordingInjector {
    inserted: Mutex<Vec<String>>,
}

impl TextInjector for RecordingInjector {
    fn insert(&self, text: &str, method: InsertMethod) -> AppResult<InsertOutcome> {
        self.inserted.lock().unwrap().push(text.to_owned());
        Ok(InsertOutcome::success(method))
    }
}

#[test]
#[ignore = "requires local sherpa-onnx model and WAV recording (run with --workspace --all-features and set VOICEDECK_SHERPA_MODEL_ID, VOICEDECK_SHERPA_MODELS_DIR, VOICEDECK_SHERPA_CORRECTION_WAV, VOICEDECK_SHERPA_LANGUAGES, VOICEDECK_SHERPA_MISHEARD, VOICEDECK_SHERPA_CANONICAL)"]
fn real_model_misheard_term_is_restored_by_pipeline_cleaning_without_asr_hotwords() {
    let model_id = ModelId::new(require_env(ENV_MODEL_ID));
    let models_dir = PathBuf::from(require_env(ENV_MODELS_DIR));
    let wav_path = PathBuf::from(require_env(ENV_CORRECTION_WAV));
    let languages = Languages::parse(&require_env(ENV_LANGUAGES))
        .unwrap_or_else(|err| panic!("invalid {ENV_LANGUAGES}: {err}"));
    let misheard = require_env(ENV_MISHEARD);
    let canonical = require_env(ENV_CANONICAL);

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
    let engine = Arc::new(
        LocalAsrEngine::new(
            backend,
            store,
            Arc::new(RealClock),
            descriptor,
            RecognitionTuning::bundled().expect("bundled recognition tuning"),
        )
        .expect("build local ASR engine"),
    );
    assert!(
        !engine.capabilities().supports_hotwords,
        "model '{model_id}' must not advertise ASR hotwords"
    );

    let (samples, sample_rate_hz) = read_wav_mono(&wav_path);
    let injector = Arc::new(RecordingInjector {
        inserted: Mutex::new(Vec::new()),
    });
    let mut pipeline = DictationPipeline::new(PipelineDeps {
        audio: Arc::new(SingleShotAudio {
            chunk: AudioChunk::new(samples, sample_rate_hz, 1),
        }),
        splitter: Arc::new(WholeChunkSplitter),
        engine: Arc::clone(&engine) as Arc<dyn AsrEngine>,
        injector: Arc::clone(&injector) as Arc<dyn TextInjector>,
        llm: None,
    });

    let learned = Term::new(
        TermId::new("learned-pair"),
        &canonical,
        TermKind::Word,
        None,
    )
    .expect("valid learned term")
    .with_source(TermSource::Learned)
    .with_aliases([misheard.as_str()]);

    let recognition = AsrOptions::new(languages);
    assert!(recognition.hotwords.is_empty());

    let request = DictationRequest {
        capture: AudioCaptureConfig {
            device_id: None,
            sample_rate_hz,
            frame_duration_ms: 20,
            fall_back_to_default: true,
        },
        recognition,
        insert_method: InsertMethod::CopyOnly,
        output: OutputTiming::AtTheEnd,
        pause_check_ms: 100,
        partial: PartialTuning {
            min_interval_ms: 100,
            poll_interval_ms: 50,
            ahead_interval_ms: 750,
        },
        continuation: ContinuationTuning { space_window_ms: 0 },
        fillers: None,
        chinese_script: None,
        terms: vec![learned],
        correction: None,
        mode: None,
        keep_audio: false,
    };

    pipeline.start(request).expect("start dictation");
    let outcome = pipeline.finish().expect("finish dictation");
    let raw = &outcome.transcript.raw_text;
    let final_text = outcome.transcript.effective_text();
    let inserted = injector.inserted.lock().unwrap().clone();

    eprintln!("real model raw output  : {raw}");
    eprintln!("pipeline cleaned output: {final_text}");

    assert!(
        raw.contains(&misheard),
        "expected raw ASR output '{raw}' to contain misheard form '{misheard}' so post-processing correction is genuinely exercised"
    );
    assert!(
        final_text.contains(&canonical),
        "expected cleaned output '{final_text}' to contain canonical form '{canonical}'"
    );
    assert!(
        !final_text.contains(&misheard),
        "expected cleaned output '{final_text}' not to retain misheard form '{misheard}'"
    );
    assert_eq!(inserted, vec![final_text.to_owned()]);

    let mut opts_with_hw = AsrOptions::new(outcome.transcript.languages.clone());
    opts_with_hw.hotwords.push(
        Term::new(TermId::new("hw-refused"), &canonical, TermKind::Word, None).expect("valid term"),
    );
    let err: AppError = engine
        .transcribe(&[0.0; 160], opts_with_hw)
        .expect_err("engine without supportsHotwords must reject hotwords");
    assert_eq!(err.kind, dictation_types::ErrorKind::Unsupported, "{err}");
}
