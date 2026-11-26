use std::path::{Component, Path};
use std::str::FromStr;

use dictation_types::{AppError, AppResult, ModelDescriptor, ProviderId};

use crate::BackendSpec;
use crate::language_names::LanguageNames;
use crate::model_facts::{
    MAX_AUDIO_SECS, SAMPLE_RATE_HZ, SUPPORTS_STREAMING, missing, number, optional_bool,
};

const ENGINE_ID: &str = "llama-cpp";

const PATH_MODEL: &str = "model";
const PATH_MMPROJ: &str = "mmproj";

/// Total context window in tokens: prompt, audio and output together. Every setting below is
/// required so the engine's built-in defaults are never relied on.
const CONTEXT_LENGTH: &str = "contextLength";
/// Maximum tokens processed per evaluation batch.
const BATCH_SIZE: &str = "batchSize";
/// Maximum output tokens generated per recognition.
const MAX_NEW_TOKENS: &str = "maxNewTokens";
const AUDIO_TOKENS_PER_SEC: &str = "audioTokensPerSec";
/// Tokens taken by the fixed chat prompt and any language prefix.
const PROMPT_TOKENS: &str = "promptTokens";
const TEMPERATURE: &str = "temperature";
const SEED: &str = "seed";
/// Transformer layers to offload when running on a graphics device.
const GPU_LAYERS: &str = "gpuLayers";

#[derive(Debug, Clone, Copy, Default)]
pub struct LlamaCppSpec;

impl LlamaCppSpec {
    pub fn new() -> Self {
        Self
    }
}

impl BackendSpec for LlamaCppSpec {
    fn engine_id(&self) -> ProviderId {
        ProviderId::new(ENGINE_ID)
    }

    fn check(&self, model: &ModelDescriptor) -> AppResult<()> {
        parse_model(model, Path::new(""))?;
        LanguageNames::of(model).map(|_| ())
    }
}

#[cfg_attr(not(feature = "llama-cpp"), allow(dead_code))]
pub(crate) struct ParsedModel {
    pub(crate) model_path: String,
    pub(crate) mmproj_path: String,
    pub(crate) sample_rate_hz: u32,
    pub(crate) context_length: u32,
    pub(crate) batch_size: u32,
    pub(crate) max_new_tokens: u32,
    pub(crate) temperature: f32,
    pub(crate) seed: u32,
    pub(crate) gpu_layers: u32,
}

/// A path that would lead out of `dir` is refused.
fn named(model: &ModelDescriptor, dir: &Path, name: &str) -> AppResult<String> {
    let relative = model.named_path(name).ok_or_else(|| {
        AppError::validation(format!("model {} names no path '{name}'", model.id))
    })?;
    let inside = Path::new(relative)
        .components()
        .all(|part| matches!(part, Component::Normal(_) | Component::CurDir));
    if !inside {
        return Err(AppError::validation(format!(
            "model {} names a path '{name}' outside its folder",
            model.id
        )));
    }
    dir.join(relative)
        .to_str()
        .map(str::to_owned)
        .ok_or_else(|| AppError::validation("the model's folder has a name the engine cannot read"))
}

fn required<T: FromStr>(model: &ModelDescriptor, name: &str) -> AppResult<T> {
    number(model, name)?.ok_or_else(|| missing(model, name))
}

fn positive_u32(model: &ModelDescriptor, name: &str) -> AppResult<u32> {
    let value: u32 = required(model, name)?;
    if value == 0 {
        return Err(AppError::validation(format!(
            "model {}: the engine setting '{name}' must be greater than zero",
            model.id
        )));
    }
    Ok(value)
}

fn positive_u64(model: &ModelDescriptor, name: &str) -> AppResult<u64> {
    let value: u64 = required(model, name)?;
    if value == 0 {
        return Err(AppError::validation(format!(
            "model {}: the engine setting '{name}' must be greater than zero",
            model.id
        )));
    }
    Ok(value)
}

pub(crate) fn parse_model(model: &ModelDescriptor, dir: &Path) -> AppResult<ParsedModel> {
    if optional_bool(model, SUPPORTS_STREAMING)? {
        return Err(AppError::validation(format!(
            "model {}: {SUPPORTS_STREAMING} must be false for '{ENGINE_ID}'",
            model.id
        )));
    }
    let model_path = named(model, dir, PATH_MODEL)?;
    let mmproj_path = named(model, dir, PATH_MMPROJ)?;
    let sample_rate_hz = positive_u32(model, SAMPLE_RATE_HZ)?;
    let max_audio_secs = positive_u64(model, MAX_AUDIO_SECS)?;
    let audio_tokens_per_sec = positive_u64(model, AUDIO_TOKENS_PER_SEC)?;
    let prompt_tokens: u64 = required(model, PROMPT_TOKENS)?;
    let context_length = positive_u32(model, CONTEXT_LENGTH)?;
    if i32::try_from(context_length).is_err() {
        return Err(AppError::validation(format!(
            "model {}: the engine setting '{CONTEXT_LENGTH}' is too large for the engine",
            model.id
        )));
    }
    let batch_size = positive_u32(model, BATCH_SIZE)?;
    if batch_size > context_length || i32::try_from(batch_size).is_err() {
        return Err(AppError::validation(format!(
            "model {}: the engine setting '{BATCH_SIZE}' must be at most {CONTEXT_LENGTH}",
            model.id
        )));
    }
    let max_new_tokens = positive_u32(model, MAX_NEW_TOKENS)?;

    let needed = max_audio_secs
        .saturating_mul(audio_tokens_per_sec)
        .saturating_add(prompt_tokens)
        .saturating_add(u64::from(max_new_tokens));
    if needed > u64::from(context_length) {
        return Err(AppError::validation(format!(
            "model {}: {MAX_AUDIO_SECS} of audio, the prompt and {MAX_NEW_TOKENS} need {needed} \
             tokens, more than {CONTEXT_LENGTH} allows",
            model.id
        )));
    }

    let temperature: f32 = required(model, TEMPERATURE)?;
    if !temperature.is_finite() || temperature < 0.0 {
        return Err(AppError::validation(format!(
            "model {}: the engine setting '{TEMPERATURE}' must be zero or positive",
            model.id
        )));
    }
    let seed: u32 = required(model, SEED)?;
    let gpu_layers: u32 = required(model, GPU_LAYERS)?;
    if i32::try_from(gpu_layers).is_err() {
        return Err(AppError::validation(format!(
            "model {}: the engine setting '{GPU_LAYERS}' is too large for the engine",
            model.id
        )));
    }

    Ok(ParsedModel {
        model_path,
        mmproj_path,
        sample_rate_hz,
        context_length,
        batch_size,
        max_new_tokens,
        temperature,
        seed,
        gpu_layers,
    })
}
