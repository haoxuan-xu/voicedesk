//! Catalog facts and launch-argument assembly for local downloadable language models.

use std::path::{Component, Path, PathBuf};
use std::str::FromStr;

use dictation_types::{
    AppError, AppResult, Language, LlmCaps, ModelDescriptor, ModelKind, ProviderId,
};
use icu_locale::{LanguageIdentifier, LocaleExpander};

use crate::template::ChatTemplateFamily;

/// Engine identifier shared by local downloadable models executed by `llama-cpp-llm`.
pub const LLAMA_CPP_ENGINE_ID: &str = "llama-cpp";

/// Named path pointing to the GGUF weight file inside the installed model folder.
pub const PATH_MODEL: &str = "model";

/// Required engine setting naming the chat template family (`hy-mt2`, `qwen3.5`).
pub const FAMILY: &str = "family";

/// Required boolean for thinking-capable families to control whether chain-of-thought is disabled.
pub const DISABLE_THINKING: &str = "disableThinking";

pub const CONTEXT_LENGTH: &str = "contextLength";
pub const BATCH_SIZE: &str = "batchSize";
pub const MAX_NEW_TOKENS: &str = "maxNewTokens";
pub const GPU_LAYERS: &str = "gpuLayers";
pub const TEMPERATURE: &str = "temperature";
pub const TOP_P: &str = "topP";
pub const TOP_K: &str = "topK";
pub const REPETITION_PENALTY: &str = "repetitionPenalty";
pub const PRESENCE_PENALTY: &str = "presencePenalty";
pub const SEED: &str = "seed";
/// Prefix for optional per-language display names understood by the model (e.g. `languageName.ja`).
pub const LANGUAGE_NAME_PREFIX: &str = "languageName.";

/// Validated model specification parsed from a catalog entry targeting `llama-cpp-llm`.
#[derive(Debug, Clone, PartialEq)]
pub struct LlamaCppLlmSpec {
    pub model_file: String,
    pub family: ChatTemplateFamily,
    pub disable_thinking: bool,
    pub context_length: u32,
    pub batch_size: u32,
    pub max_new_tokens: u32,
    pub gpu_layers: u32,
    pub temperature: f32,
    pub top_p: f32,
    pub top_k: i32,
    pub repetition_penalty: f32,
    pub presence_penalty: f32,
    pub seed: u32,
    pub language_names: Vec<(Language, String)>,
}

impl LlamaCppLlmSpec {
    pub fn engine_id() -> ProviderId {
        ProviderId::new(LLAMA_CPP_ENGINE_ID)
    }

    pub fn capabilities(&self) -> LlmCaps {
        let mut caps = LlmCaps::new(true, true);
        caps.max_context_tokens = Some(self.context_length);
        caps
    }

    pub fn model_path(&self, model_dir: &Path) -> PathBuf {
        model_dir.join(&self.model_file)
    }

    /// Resolves the model's preferred name for `target` from catalog `languageName.<tag>` entries:
    /// exact canonical tag first, then primary + script without region, then bare primary subtag.
    pub fn language_name_for(&self, target: &Language) -> Option<&str> {
        resolve_language_name(&self.language_names, target)
    }

    /// Builds CLI arguments for launching `llama-cpp-llm` against the model installed in `model_dir`.
    pub fn helper_args(
        &self,
        model_dir: &Path,
        device: &str,
        threads: u32,
        penalty_last_n: i32,
    ) -> AppResult<Vec<String>> {
        let device = device.trim();
        if device.is_empty() {
            return Err(AppError::validation(
                "local LLM compute device must not be empty",
            ));
        }
        if threads == 0 || i32::try_from(threads).is_err() {
            return Err(AppError::validation(
                "local LLM thread count must be a positive 32-bit integer",
            ));
        }
        if penalty_last_n <= 0 {
            return Err(AppError::validation(
                "local LLM penalty_last_n must be greater than zero",
            ));
        }
        let model_path = self.model_path(model_dir);
        let model_path_str = model_path.to_str().ok_or_else(|| {
            AppError::validation("the model folder path cannot be represented as UTF-8")
        })?;
        let mut args = vec![
            "--model".to_owned(),
            model_path_str.to_owned(),
            "--family".to_owned(),
            self.family.as_str().to_owned(),
            "--context-length".to_owned(),
            self.context_length.to_string(),
            "--batch-size".to_owned(),
            self.batch_size.to_string(),
            "--max-tokens".to_owned(),
            self.max_new_tokens.to_string(),
            "--gpu-layers".to_owned(),
            self.gpu_layers.to_string(),
            "--device".to_owned(),
            device.to_owned(),
            "--threads".to_owned(),
            threads.to_string(),
            "--seed".to_owned(),
            self.seed.to_string(),
            "--temperature".to_owned(),
            self.temperature.to_string(),
            "--top-p".to_owned(),
            self.top_p.to_string(),
            "--top-k".to_owned(),
            self.top_k.to_string(),
            "--repetition-penalty".to_owned(),
            self.repetition_penalty.to_string(),
            "--presence-penalty".to_owned(),
            self.presence_penalty.to_string(),
            "--penalty-last-n".to_owned(),
            penalty_last_n.to_string(),
        ];
        if self.disable_thinking {
            args.push("--disable-thinking".to_owned());
        }
        Ok(args)
    }
}

fn inferred_script(target: &Language) -> Option<String> {
    if let Some(script) = target.script_subtag() {
        return Some(script.to_owned());
    }
    let mut id = LanguageIdentifier::try_from_str(&target.code()).ok()?;
    LocaleExpander::new_extended().maximize(&mut id);
    id.script.map(|script| script.to_string())
}

fn resolve_language_name<'a>(
    entries: &'a [(Language, String)],
    target: &Language,
) -> Option<&'a str> {
    let canonical_target = target.canonical();
    let target_code = canonical_target.code();
    if let Some((_, name)) = entries
        .iter()
        .find(|(lang, _)| lang.canonical().code() == target_code)
    {
        return Some(name.as_str());
    }
    let target_primary = target.canonical_primary();
    if let Some(script) = inferred_script(target)
        && let Some((_, name)) = entries.iter().find(|(lang, _)| {
            lang.canonical_primary() == target_primary
                && lang
                    .script_subtag()
                    .is_some_and(|entry_script| entry_script.eq_ignore_ascii_case(&script))
                && lang.region().is_none()
        })
    {
        return Some(name.as_str());
    }
    entries
        .iter()
        .find(|(lang, _)| {
            lang.script_subtag().is_none()
                && lang.region().is_none()
                && lang.canonical_primary() == target_primary
        })
        .map(|(_, name)| name.as_str())
}

/// Formats a target language prompt label using `languageName.<tag>` settings on `descriptor`
/// when available (for example `"Japanese (ja)"`), returning `None` when the model declares no
/// display name for `target`.
pub fn format_target_language_for_model(
    descriptor: &ModelDescriptor,
    target: &Language,
) -> Option<String> {
    let entries: Vec<(Language, String)> = descriptor
        .engine_settings
        .iter()
        .filter_map(|(key, value)| {
            let code = key.strip_prefix(LANGUAGE_NAME_PREFIX)?;
            let lang = Language::parse(code).ok()?;
            let trimmed = value.trim();
            (!trimmed.is_empty()).then(|| (lang, trimmed.to_owned()))
        })
        .collect();
    let name = resolve_language_name(&entries, target)?;
    Some(format!("{name} ({})", target.code()))
}

fn missing(model: &ModelDescriptor, name: &str) -> AppError {
    AppError::validation(format!("model {} has no engine setting '{name}'", model.id))
}

fn required_number<T: FromStr>(model: &ModelDescriptor, name: &str) -> AppResult<T> {
    let raw = model
        .engine_setting(name)
        .ok_or_else(|| missing(model, name))?;
    raw.trim().parse::<T>().map_err(|_| {
        AppError::validation(format!(
            "model {}: the engine setting '{name}' is not a usable number: '{raw}'",
            model.id
        ))
    })
}

fn parse_bool(model: &ModelDescriptor, name: &str, raw: &str) -> AppResult<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" => Ok(true),
        "false" => Ok(false),
        other => Err(AppError::validation(format!(
            "model {}: the engine setting '{name}' must be true or false, got '{other}'",
            model.id
        ))),
    }
}

fn positive_i32_u32(model: &ModelDescriptor, name: &str) -> AppResult<u32> {
    let value: u32 = required_number(model, name)?;
    if value == 0 {
        return Err(AppError::validation(format!(
            "model {}: the engine setting '{name}' must be greater than zero",
            model.id
        )));
    }
    if i32::try_from(value).is_err() {
        return Err(AppError::validation(format!(
            "model {}: the engine setting '{name}' exceeds engine limits",
            model.id
        )));
    }
    Ok(value)
}

fn named_inside(model: &ModelDescriptor, name: &str) -> AppResult<String> {
    let relative = model.named_path(name).ok_or_else(|| {
        AppError::validation(format!("model {} names no path '{name}'", model.id))
    })?;
    let inside = !relative.is_empty()
        && Path::new(relative)
            .components()
            .all(|part| matches!(part, Component::Normal(_) | Component::CurDir));
    if !inside {
        return Err(AppError::validation(format!(
            "model {} names a path '{name}' outside its folder",
            model.id
        )));
    }
    Ok(relative.to_owned())
}

/// Validates and extracts `llama-cpp-llm` settings from a downloadable local LLM catalog entry.
pub fn parse_llama_cpp_spec(model: &ModelDescriptor) -> AppResult<LlamaCppLlmSpec> {
    model.validate()?;
    if model.kind != ModelKind::Llm {
        return Err(AppError::validation(format!(
            "model {} is not a language model",
            model.id
        )));
    }
    if model.provided_by_system || model.runs_in_cloud {
        return Err(AppError::validation(format!(
            "model {} is not a downloadable local language model",
            model.id
        )));
    }
    if model.engine.as_str() != LLAMA_CPP_ENGINE_ID {
        return Err(AppError::validation(format!(
            "model {} targets engine '{}', expected '{LLAMA_CPP_ENGINE_ID}'",
            model.id, model.engine
        )));
    }

    let model_file = named_inside(model, PATH_MODEL)?;
    let raw_family = model
        .engine_setting(FAMILY)
        .ok_or_else(|| missing(model, FAMILY))?;
    let family: ChatTemplateFamily = raw_family.parse()?;

    let disable_thinking = match model.engine_setting(DISABLE_THINKING) {
        Some(raw) => {
            let value = parse_bool(model, DISABLE_THINKING, raw)?;
            if value && !family.supports_thinking_toggle() {
                return Err(AppError::validation(format!(
                    "model {}: family '{}' does not support '{DISABLE_THINKING}'",
                    model.id, family
                )));
            }
            value
        }
        None if family.supports_thinking_toggle() => {
            return Err(missing(model, DISABLE_THINKING));
        }
        None => false,
    };

    let context_length = positive_i32_u32(model, CONTEXT_LENGTH)?;
    let batch_size = positive_i32_u32(model, BATCH_SIZE)?;
    if batch_size > context_length {
        return Err(AppError::validation(format!(
            "model {}: '{BATCH_SIZE}' ({batch_size}) must not exceed '{CONTEXT_LENGTH}' ({context_length})",
            model.id
        )));
    }
    let max_new_tokens = positive_i32_u32(model, MAX_NEW_TOKENS)?;
    if max_new_tokens >= context_length {
        return Err(AppError::validation(format!(
            "model {}: '{MAX_NEW_TOKENS}' ({max_new_tokens}) must be smaller than '{CONTEXT_LENGTH}' ({context_length})",
            model.id
        )));
    }
    let gpu_layers: u32 = required_number(model, GPU_LAYERS)?;
    if i32::try_from(gpu_layers).is_err() {
        return Err(AppError::validation(format!(
            "model {}: '{GPU_LAYERS}' exceeds engine limits",
            model.id
        )));
    }
    let temperature: f32 = required_number(model, TEMPERATURE)?;
    if !temperature.is_finite() || temperature < 0.0 {
        return Err(AppError::validation(format!(
            "model {}: '{TEMPERATURE}' must be a finite non-negative number",
            model.id
        )));
    }
    let top_p: f32 = required_number(model, TOP_P)?;
    if !top_p.is_finite() || top_p <= 0.0 || top_p > 1.0 {
        return Err(AppError::validation(format!(
            "model {}: '{TOP_P}' must be in (0, 1]",
            model.id
        )));
    }
    let top_k: i32 = required_number(model, TOP_K)?;
    if top_k < 0 {
        return Err(AppError::validation(format!(
            "model {}: '{TOP_K}' must be zero or positive",
            model.id
        )));
    }
    let repetition_penalty: f32 = required_number(model, REPETITION_PENALTY)?;
    if !repetition_penalty.is_finite() || repetition_penalty < 1.0 {
        return Err(AppError::validation(format!(
            "model {}: '{REPETITION_PENALTY}' must be a finite number >= 1.0",
            model.id
        )));
    }
    let presence_penalty: f32 = required_number(model, PRESENCE_PENALTY)?;
    if !presence_penalty.is_finite() {
        return Err(AppError::validation(format!(
            "model {}: '{PRESENCE_PENALTY}' must be a finite number",
            model.id
        )));
    }
    let seed: u32 = required_number(model, SEED)?;
    let mut language_names = Vec::new();
    for (setting, value) in &model.engine_settings {
        let Some(code) = setting.strip_prefix(LANGUAGE_NAME_PREFIX) else {
            continue;
        };
        let language = Language::parse(code).map_err(|err| {
            AppError::validation(format!(
                "model {}: the engine setting '{setting}' does not name a language: {}",
                model.id, err.message
            ))
        })?;
        let trimmed = value.trim();
        if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
            return Err(AppError::validation(format!(
                "model {}: the engine setting '{setting}' must be a non-empty plain string",
                model.id
            )));
        }
        language_names.push((language, trimmed.to_owned()));
    }

    Ok(LlamaCppLlmSpec {
        model_file,
        family,
        disable_thinking,
        context_length,
        batch_size,
        max_new_tokens,
        gpu_layers,
        temperature,
        top_p,
        top_k,
        repetition_penalty,
        presence_penalty,
        seed,
        language_names,
    })
}
