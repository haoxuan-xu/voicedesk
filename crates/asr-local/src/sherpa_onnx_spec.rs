use std::path::{Component, Path};
use std::str::FromStr;

use dictation_types::{AppError, AppResult, ModelDescriptor, ProviderId};

use crate::BackendSpec;
use crate::language_names::LanguageNames;
use crate::model_facts::{
    MAX_AUDIO_SECS, SAMPLE_RATE_HZ, SUPPORTS_HOTWORDS, SUPPORTS_STREAMING, missing, number,
    optional_bool,
};

const ENGINE_ID: &str = "sherpa-onnx";

const FAMILY: &str = "family";

const FAMILY_QWEN3_ASR: &str = "qwen3-asr";
const FAMILY_SENSE_VOICE: &str = "sense-voice";
const FAMILY_WHISPER: &str = "whisper";
const FAMILY_NEMO_TRANSDUCER: &str = "nemo-transducer";
const FAMILY_FUNASR_NANO: &str = "funasr-nano";

/// Whether numbers, dates and the like are normalised to written form: `true` or `false`.
const USE_ITN: &str = "useItn";
/// Silence appended after the audio, in frames.
const TAIL_PADDINGS: &str = "tailPaddings";
const DECODING_METHOD: &str = "decodingMethod";
const DECODING_GREEDY_SEARCH: &str = "greedy_search";
const DECODING_MODIFIED_BEAM_SEARCH: &str = "modified_beam_search";
const SYSTEM_PROMPT: &str = "systemPrompt";
const USER_PROMPT: &str = "userPrompt";

/// In tokens: prompt, audio and output together. These settings are all required; the
/// engine's built-in defaults are never used.
const MAX_TOTAL_LEN: &str = "maxTotalLen";
/// In tokens.
const MAX_NEW_TOKENS: &str = "maxNewTokens";
const AUDIO_TOKENS_PER_SEC: &str = "audioTokensPerSec";
/// Tokens taken by the fixed part of the prompt.
const PROMPT_TOKENS: &str = "promptTokens";
const TEMPERATURE: &str = "temperature";
const TOP_P: &str = "topP";
const SEED: &str = "seed";
/// Must match the feature size the model was trained on.
const FEATURE_DIM: &str = "featureDim";

const PATH_MODEL: &str = "model";
const PATH_TOKENS: &str = "tokens";
const PATH_JOINER: &str = "joiner";
const PATH_ENCODER_ADAPTOR: &str = "encoder_adaptor";
const PATH_LLM: &str = "llm";
const PATH_EMBEDDING: &str = "embedding";
const PATH_CONV_FRONTEND: &str = "conv_frontend";
const PATH_ENCODER: &str = "encoder";
const PATH_DECODER: &str = "decoder";
const PATH_TOKENIZER: &str = "tokenizer";

#[derive(Debug, Clone, Copy, Default)]
pub struct SherpaOnnxSpec;

impl SherpaOnnxSpec {
    pub fn new() -> Self {
        Self
    }
}

impl BackendSpec for SherpaOnnxSpec {
    fn engine_id(&self) -> ProviderId {
        ProviderId::new(ENGINE_ID)
    }

    fn check(&self, model: &ModelDescriptor) -> AppResult<()> {
        parse_model(model, Path::new(""))?;
        LanguageNames::of(model).map(|_| ())
    }
}

#[cfg_attr(not(feature = "sherpa-onnx"), allow(dead_code))]
pub(crate) struct ParsedModel {
    pub(crate) sample_rate: i32,
    pub(crate) family: ModelFamily,
    pub(crate) limits: Limits,
}

#[cfg_attr(not(feature = "sherpa-onnx"), allow(dead_code))]
#[derive(Default)]
pub(crate) struct Limits {
    pub(crate) max_new_tokens: Option<usize>,
}

#[cfg_attr(not(feature = "sherpa-onnx"), allow(dead_code))]
pub(crate) enum ModelFamily {
    Qwen3Asr {
        conv_frontend: String,
        encoder: String,
        decoder: String,
        tokenizer: String,
        max_total_len: i32,
        max_new_tokens: i32,
        temperature: f32,
        top_p: f32,
        seed: i32,
        feature_dim: i32,
    },
    SenseVoice {
        model: String,
        tokens: String,
        use_itn: bool,
    },
    Whisper {
        encoder: String,
        decoder: String,
        tokens: String,
        tail_paddings: i32,
    },
    NemoTransducer {
        encoder: String,
        decoder: String,
        joiner: String,
        tokens: String,
        decoding_method: String,
    },
    FunAsrNano {
        encoder_adaptor: String,
        llm: String,
        embedding: String,
        tokenizer: String,
        system_prompt: String,
        user_prompt: String,
        max_new_tokens: i32,
        temperature: f32,
        top_p: f32,
        seed: i32,
        use_itn: bool,
    },
}

fn setting<'a>(model: &'a ModelDescriptor, name: &str) -> AppResult<&'a str> {
    model
        .engine_setting(name)
        .ok_or_else(|| missing(model, name))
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

fn flag(model: &ModelDescriptor, name: &str) -> AppResult<bool> {
    match setting(model, name)?.trim() {
        "true" => Ok(true),
        "false" => Ok(false),
        other => Err(AppError::validation(format!(
            "model {}: the engine setting '{name}' must be true or false, not '{other}'",
            model.id
        ))),
    }
}

fn parse_qwen3_asr(model: &ModelDescriptor, dir: &Path) -> AppResult<(ModelFamily, Limits)> {
    let conv_frontend = named(model, dir, PATH_CONV_FRONTEND)?;
    let encoder = named(model, dir, PATH_ENCODER)?;
    let decoder = named(model, dir, PATH_DECODER)?;
    let tokenizer = named(model, dir, PATH_TOKENIZER)?;
    let max_total_len: i32 = required(model, MAX_TOTAL_LEN)?;
    let max_new_tokens: i32 = required(model, MAX_NEW_TOKENS)?;
    let temperature: f32 = required(model, TEMPERATURE)?;
    let top_p: f32 = required(model, TOP_P)?;
    let seed: i32 = required(model, SEED)?;

    let max_audio_secs: u64 = required(model, MAX_AUDIO_SECS)?;
    let per_sec: u64 = required(model, AUDIO_TOKENS_PER_SEC)?;
    let prompt: u64 = required(model, PROMPT_TOKENS)?;
    let needed = max_audio_secs
        .saturating_mul(per_sec)
        .saturating_add(prompt)
        .saturating_add(u64::try_from(max_new_tokens).unwrap_or(0));
    if max_new_tokens <= 0 || needed > u64::try_from(max_total_len).unwrap_or(0) {
        return Err(AppError::validation(format!(
            "model {}: {MAX_AUDIO_SECS} of audio, the prompt and {MAX_NEW_TOKENS} need {needed} \
             tokens, more than {MAX_TOTAL_LEN} allows",
            model.id
        )));
    }
    let feature_dim: i32 = required(model, FEATURE_DIM)?;
    let limits = Limits {
        max_new_tokens: Some(usize::try_from(max_new_tokens).unwrap_or(0)),
    };
    Ok((
        ModelFamily::Qwen3Asr {
            conv_frontend,
            encoder,
            decoder,
            tokenizer,
            max_total_len,
            max_new_tokens,
            temperature,
            top_p,
            seed,
            feature_dim,
        },
        limits,
    ))
}

fn parse_sense_voice(model: &ModelDescriptor, dir: &Path) -> AppResult<ModelFamily> {
    let model_path = named(model, dir, PATH_MODEL)?;
    let use_itn = flag(model, USE_ITN)?;
    let tokens = named(model, dir, PATH_TOKENS)?;
    Ok(ModelFamily::SenseVoice {
        model: model_path,
        tokens,
        use_itn,
    })
}

fn parse_whisper(model: &ModelDescriptor, dir: &Path) -> AppResult<ModelFamily> {
    let encoder = named(model, dir, PATH_ENCODER)?;
    let decoder = named(model, dir, PATH_DECODER)?;
    let tail_paddings = required(model, TAIL_PADDINGS)?;
    let tokens = named(model, dir, PATH_TOKENS)?;
    Ok(ModelFamily::Whisper {
        encoder,
        decoder,
        tokens,
        tail_paddings,
    })
}

fn parse_nemo_transducer(model: &ModelDescriptor, dir: &Path) -> AppResult<ModelFamily> {
    let encoder = named(model, dir, PATH_ENCODER)?;
    let decoder = named(model, dir, PATH_DECODER)?;
    let joiner = named(model, dir, PATH_JOINER)?;
    let tokens = named(model, dir, PATH_TOKENS)?;
    let decoding_method = setting(model, DECODING_METHOD)?;
    if !matches!(
        decoding_method,
        DECODING_GREEDY_SEARCH | DECODING_MODIFIED_BEAM_SEARCH
    ) {
        return Err(AppError::validation(format!(
            "model {}: the engine setting '{DECODING_METHOD}' must be '{DECODING_GREEDY_SEARCH}' \
             or '{DECODING_MODIFIED_BEAM_SEARCH}', not '{decoding_method}'",
            model.id
        )));
    }
    Ok(ModelFamily::NemoTransducer {
        encoder,
        decoder,
        joiner,
        tokens,
        decoding_method: decoding_method.to_owned(),
    })
}

fn parse_funasr_nano(model: &ModelDescriptor, dir: &Path) -> AppResult<(ModelFamily, Limits)> {
    let encoder_adaptor = named(model, dir, PATH_ENCODER_ADAPTOR)?;
    let llm = named(model, dir, PATH_LLM)?;
    let embedding = named(model, dir, PATH_EMBEDDING)?;
    let tokenizer = named(model, dir, PATH_TOKENIZER)?;
    let system_prompt = setting(model, SYSTEM_PROMPT)?.to_owned();
    let user_prompt = setting(model, USER_PROMPT)?.to_owned();
    let max_new_tokens: i32 = required(model, MAX_NEW_TOKENS)?;
    let temperature: f32 = required(model, TEMPERATURE)?;
    let top_p: f32 = required(model, TOP_P)?;
    let seed: i32 = required(model, SEED)?;
    let use_itn = flag(model, USE_ITN)?;
    let limits = Limits {
        max_new_tokens: Some(usize::try_from(max_new_tokens).unwrap_or(0)),
    };
    Ok((
        ModelFamily::FunAsrNano {
            encoder_adaptor,
            llm,
            embedding,
            tokenizer,
            system_prompt,
            user_prompt,
            max_new_tokens,
            temperature,
            top_p,
            seed,
            use_itn,
        },
        limits,
    ))
}

pub(crate) fn parse_model(model: &ModelDescriptor, dir: &Path) -> AppResult<ParsedModel> {
    if optional_bool(model, SUPPORTS_STREAMING)? {
        return Err(AppError::validation(format!(
            "model {}: {SUPPORTS_STREAMING} must be false for '{ENGINE_ID}' offline families",
            model.id
        )));
    }
    if optional_bool(model, SUPPORTS_HOTWORDS)? {
        return Err(AppError::validation(format!(
            "model {}: {SUPPORTS_HOTWORDS} must be false for '{ENGINE_ID}' offline families",
            model.id
        )));
    }
    let (family, limits) = match setting(model, FAMILY)? {
        FAMILY_QWEN3_ASR => parse_qwen3_asr(model, dir)?,
        FAMILY_SENSE_VOICE => (parse_sense_voice(model, dir)?, Limits::default()),
        FAMILY_WHISPER => (parse_whisper(model, dir)?, Limits::default()),
        FAMILY_FUNASR_NANO => parse_funasr_nano(model, dir)?,
        FAMILY_NEMO_TRANSDUCER => (parse_nemo_transducer(model, dir)?, Limits::default()),
        other => {
            return Err(AppError::unsupported(format!(
                "model {}: this build cannot run models of the family '{other}'",
                model.id
            )));
        }
    };
    let sample_rate = required(model, SAMPLE_RATE_HZ)?;
    Ok(ParsedModel {
        sample_rate,
        family,
        limits,
    })
}
