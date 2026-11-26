use std::path::{Component, Path};
use std::str::FromStr;

use dictation_types::{
    AppError, AppResult, ModelDescriptor, ModelKind, ProviderId, check_relative_path,
};

use crate::model_facts::{SAMPLE_RATE_HZ, missing, number};

const ENGINE_ID: &str = "sherpa-onnx";

const SEGMENTATION_FAMILY: &str = "segmentationFamily";
const FAMILY_PYANNOTE: &str = "pyannote";

/// Sliding-window shift as a fraction of the segmentation model's window size, in (0, 1].
const WINDOW_SHIFT_RATIO: &str = "windowShiftRatio";

const PATH_SEGMENTATION: &str = "segmentation";
const PATH_EMBEDDING: &str = "embedding";

#[derive(Debug, Clone, Copy, Default)]
pub struct SherpaOnnxDiarizationSpec;

impl SherpaOnnxDiarizationSpec {
    pub fn new() -> Self {
        Self
    }

    pub fn engine_id(&self) -> ProviderId {
        ProviderId::new(ENGINE_ID)
    }

    /// Checks a diarization catalog entry without loading model weights.
    pub fn check(&self, model: &ModelDescriptor) -> AppResult<()> {
        parse_diarization_model(model, Path::new("")).map(|_| ())
    }
}

#[cfg_attr(not(feature = "sherpa-onnx"), allow(dead_code))]
pub(crate) struct ParsedDiarizationModel {
    pub(crate) sample_rate_hz: u32,
    pub(crate) segmentation: SegmentationModel,
    pub(crate) segmentation_relative: String,
    pub(crate) embedding: String,
    pub(crate) embedding_relative: String,
}

#[cfg_attr(not(feature = "sherpa-onnx"), allow(dead_code))]
pub(crate) enum SegmentationModel {
    Pyannote {
        model: String,
        window_shift_ratio: f32,
    },
}

fn setting<'a>(model: &'a ModelDescriptor, name: &str) -> AppResult<&'a str> {
    model
        .engine_setting(name)
        .ok_or_else(|| missing(model, name))
}

fn required<T: FromStr>(model: &ModelDescriptor, name: &str) -> AppResult<T> {
    number(model, name)?.ok_or_else(|| missing(model, name))
}

/// Resolves a required relative path inside `dir`, refusing any path that escapes it.
fn named(model: &ModelDescriptor, dir: &Path, name: &str) -> AppResult<(String, String)> {
    let relative = model.named_path(name).ok_or_else(|| {
        AppError::validation(format!("model {} names no path '{name}'", model.id))
    })?;
    check_relative_path(relative, &format!("model {} path '{name}'", model.id))?;
    let inside = Path::new(relative)
        .components()
        .all(|part| matches!(part, Component::Normal(_) | Component::CurDir));
    if !inside {
        return Err(AppError::validation(format!(
            "model {} names a path '{name}' outside its folder",
            model.id
        )));
    }
    let resolved = dir
        .join(relative)
        .to_str()
        .map(str::to_owned)
        .ok_or_else(|| {
            AppError::validation("the model's folder has a name the engine cannot read")
        })?;
    Ok((resolved, relative.to_owned()))
}

pub(crate) fn parse_diarization_model(
    model: &ModelDescriptor,
    dir: &Path,
) -> AppResult<ParsedDiarizationModel> {
    if model.kind != ModelKind::Diarization {
        return Err(AppError::validation(format!(
            "model {} is not a speaker diarization model",
            model.id
        )));
    }
    if model.engine.as_str() != ENGINE_ID {
        return Err(AppError::validation(format!(
            "model {} targets engine '{}', not '{ENGINE_ID}'",
            model.id, model.engine
        )));
    }

    let sample_rate_hz: u32 = required(model, SAMPLE_RATE_HZ)?;
    if sample_rate_hz == 0 || i32::try_from(sample_rate_hz).is_err() {
        return Err(AppError::validation(format!(
            "model {}: {SAMPLE_RATE_HZ} must be a positive rate the engine accepts",
            model.id
        )));
    }

    let (segmentation_path, segmentation_relative) = named(model, dir, PATH_SEGMENTATION)?;
    let (embedding, embedding_relative) = named(model, dir, PATH_EMBEDDING)?;

    let segmentation = match setting(model, SEGMENTATION_FAMILY)?.trim() {
        FAMILY_PYANNOTE => {
            let window_shift_ratio: f32 = required(model, WINDOW_SHIFT_RATIO)?;
            if !(window_shift_ratio.is_finite()
                && window_shift_ratio > 0.0
                && window_shift_ratio <= 1.0)
            {
                return Err(AppError::validation(format!(
                    "model {}: {WINDOW_SHIFT_RATIO} must be in (0, 1], not {window_shift_ratio}",
                    model.id
                )));
            }
            SegmentationModel::Pyannote {
                model: segmentation_path,
                window_shift_ratio,
            }
        }
        other => {
            return Err(AppError::unsupported(format!(
                "model {}: this build cannot run diarization segmentation family '{other}'",
                model.id
            )));
        }
    };

    Ok(ParsedDiarizationModel {
        sample_rate_hz,
        segmentation,
        segmentation_relative,
        embedding,
        embedding_relative,
    })
}
