use std::path::Path;
use std::sync::{Mutex, PoisonError};

use dictation_api::SpeakerDiarizer;
use dictation_types::{
    AppError, AppResult, DiarizationOptions, ModelDescriptor, ProviderId, SpeakerSegment,
};
use sherpa_onnx::{
    FastClusteringConfig, OfflineSpeakerDiarization, OfflineSpeakerDiarizationConfig,
    OfflineSpeakerSegmentationModelConfig, OfflineSpeakerSegmentationPyannoteModelConfig,
    SpeakerEmbeddingExtractorConfig,
};

use crate::RecognitionTuning;
use crate::sherpa_onnx_diarization_spec::{
    SegmentationModel, SherpaOnnxDiarizationSpec, parse_diarization_model,
};

/// Sentinel telling the clustering stage to determine speaker count from the threshold.
const AUTO_NUM_CLUSTERS: i32 = -1;
const MS_PER_SECOND: f64 = 1000.0;

pub struct SherpaOnnxDiarizer {
    /// One diarization run at a time: per-call clustering options are updated on the instance.
    diarizer: Mutex<OfflineSpeakerDiarization>,
    base_config: OfflineSpeakerDiarizationConfig,
    sample_rate_hz: u32,
}

impl SherpaOnnxDiarizer {
    /// Loads a speaker diarization model entry from `dir` using `tuning`.
    /// All model paths and parameters are read from the catalog entry and `tuning`;
    /// none of the engine's built-in defaults are relied on.
    pub fn load(
        model: &ModelDescriptor,
        dir: &Path,
        tuning: &RecognitionTuning,
    ) -> AppResult<Self> {
        tuning.validate()?;
        let parsed = parse_diarization_model(model, dir)?;

        let required_files = [
            ("segmentation", &parsed.segmentation_relative),
            ("embedding", &parsed.embedding_relative),
        ];
        for (name, relative) in required_files {
            if !dir.join(relative).is_file() {
                return Err(AppError::model(format!(
                    "model {} is missing '{name}' at '{relative}'",
                    model.id
                )));
            }
        }

        let num_threads = i32::try_from(tuning.threads()).unwrap_or(1);
        let provider = Some(
            tuning
                .execution_provider_for(&SherpaOnnxDiarizationSpec::new().engine_id())?
                .to_owned(),
        );
        let segmentation = match parsed.segmentation {
            SegmentationModel::Pyannote {
                model,
                window_shift_ratio,
            } => OfflineSpeakerSegmentationModelConfig {
                pyannote: OfflineSpeakerSegmentationPyannoteModelConfig {
                    model: Some(model),
                    window_shift_ratio,
                },
                num_threads,
                debug: false,
                provider: provider.clone(),
            },
        };

        let base_config = OfflineSpeakerDiarizationConfig {
            segmentation,
            embedding: SpeakerEmbeddingExtractorConfig {
                model: Some(parsed.embedding),
                num_threads,
                debug: false,
                provider,
            },
            clustering: FastClusteringConfig {
                num_clusters: AUTO_NUM_CLUSTERS,
                threshold: tuning.diarization.cluster_threshold,
                compute_confidence: false,
            },
            min_duration_on: tuning.diarization.min_duration_on_secs,
            min_duration_off: tuning.diarization.min_duration_off_secs,
        };

        let diarizer = OfflineSpeakerDiarization::create(&base_config).ok_or_else(|| {
            AppError::asr(format!(
                "the engine could not load diarization model {} from '{}'",
                model.id,
                dir.display()
            ))
        })?;

        let engine_rate = diarizer.sample_rate();
        if engine_rate > 0 && u32::try_from(engine_rate).ok() != Some(parsed.sample_rate_hz) {
            return Err(AppError::validation(format!(
                "model {} declares sampleRateHz {} but the loaded model expects {} Hz",
                model.id, parsed.sample_rate_hz, engine_rate
            )));
        }

        Ok(Self {
            diarizer: Mutex::new(diarizer),
            base_config,
            sample_rate_hz: parsed.sample_rate_hz,
        })
    }
}

fn secs_to_ms(secs: f32) -> AppResult<u64> {
    if !secs.is_finite() {
        return Err(AppError::asr(
            "the engine returned a non-finite segment timestamp",
        ));
    }
    let clamped = f64::from(secs).max(0.0);
    Ok((clamped * MS_PER_SECOND).round() as u64)
}

impl SpeakerDiarizer for SherpaOnnxDiarizer {
    fn id(&self) -> ProviderId {
        SherpaOnnxDiarizationSpec::new().engine_id()
    }

    fn sample_rate_hz(&self) -> u32 {
        self.sample_rate_hz
    }

    fn diarize(
        &self,
        samples: &[f32],
        sample_rate_hz: u32,
        opts: DiarizationOptions,
    ) -> AppResult<Vec<SpeakerSegment>> {
        opts.validate()?;
        if sample_rate_hz != self.sample_rate_hz {
            return Err(AppError::validation(format!(
                "expected mono audio at {} Hz, got {} Hz",
                self.sample_rate_hz, sample_rate_hz
            )));
        }
        if samples.is_empty() {
            return Ok(Vec::new());
        }
        if i32::try_from(samples.len()).is_err() {
            return Err(AppError::validation(
                "the recording has more samples than the engine can process at once",
            ));
        }

        let num_clusters = match opts.speaker_count_hint {
            Some(count) => i32::try_from(count).map_err(|_| {
                AppError::validation("speaker_count_hint exceeds the engine's limit")
            })?,
            None => AUTO_NUM_CLUSTERS,
        };

        let mut call_config = self.base_config.clone();
        call_config.clustering.num_clusters = num_clusters;

        let diarizer = self.diarizer.lock().unwrap_or_else(PoisonError::into_inner);
        diarizer.set_config(&call_config);
        let result = diarizer
            .process(samples)
            .ok_or_else(|| AppError::asr("the engine returned no diarization result"))?;

        let mut segments = Vec::new();
        for raw in result.sort_by_start_time() {
            let start_ms = secs_to_ms(raw.start)?;
            let end_ms = secs_to_ms(raw.end)?.max(start_ms);
            let speaker = u32::try_from(raw.speaker).map_err(|_| {
                AppError::asr(format!(
                    "the engine returned a negative speaker index: {}",
                    raw.speaker
                ))
            })?;
            segments.push(SpeakerSegment::new(start_ms, end_ms, speaker)?);
        }
        segments.sort_by_key(|seg| (seg.start_ms, seg.end_ms, seg.speaker));
        Ok(segments)
    }
}
