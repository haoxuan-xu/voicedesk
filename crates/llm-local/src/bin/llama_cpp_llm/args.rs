use std::path::PathBuf;

use llm_local::ChatTemplateFamily;

const FLAG_MODEL: &str = "--model";
const FLAG_FAMILY: &str = "--family";
const FLAG_DISABLE_THINKING: &str = "--disable-thinking";
const FLAG_CONTEXT_LENGTH: &str = "--context-length";
const FLAG_BATCH_SIZE: &str = "--batch-size";
const FLAG_MAX_TOKENS: &str = "--max-tokens";
const FLAG_GPU_LAYERS: &str = "--gpu-layers";
const FLAG_DEVICE: &str = "--device";
const FLAG_THREADS: &str = "--threads";
const FLAG_SEED: &str = "--seed";
const FLAG_TEMPERATURE: &str = "--temperature";
const FLAG_TOP_P: &str = "--top-p";
const FLAG_TOP_K: &str = "--top-k";
const FLAG_REPETITION_PENALTY: &str = "--repetition-penalty";
const FLAG_PRESENCE_PENALTY: &str = "--presence-penalty";
const FLAG_PENALTY_LAST_N: &str = "--penalty-last-n";

/// Startup settings passed by the host; none carries a built-in default.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct HelperConfig {
    pub model_path: PathBuf,
    pub family: ChatTemplateFamily,
    pub disable_thinking: bool,
    pub context_length: u32,
    pub batch_size: u32,
    pub max_tokens: Option<u32>,
    pub gpu_layers: u32,
    pub device: String,
    pub threads: u32,
    pub seed: Option<u32>,
    pub temperature: Option<f32>,
    pub top_p: Option<f32>,
    pub top_k: Option<i32>,
    pub repetition_penalty: Option<f32>,
    pub presence_penalty: Option<f32>,
    pub penalty_last_n: Option<i32>,
}

pub(crate) fn parse<I, S>(args: I) -> Result<HelperConfig, String>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let mut model_path: Option<PathBuf> = None;
    let mut family: Option<ChatTemplateFamily> = None;
    let mut disable_thinking: Option<bool> = None;
    let mut context_length: Option<u32> = None;
    let mut batch_size: Option<u32> = None;
    let mut max_tokens: Option<u32> = None;
    let mut gpu_layers: Option<u32> = None;
    let mut device: Option<String> = None;
    let mut threads: Option<u32> = None;
    let mut seed: Option<u32> = None;
    let mut temperature: Option<f32> = None;
    let mut top_p: Option<f32> = None;
    let mut top_k: Option<i32> = None;
    let mut repetition_penalty: Option<f32> = None;
    let mut presence_penalty: Option<f32> = None;
    let mut penalty_last_n: Option<i32> = None;

    let mut iter = args.into_iter().map(Into::into);
    while let Some(arg) = iter.next() {
        let (flag, inline_value) = match arg.split_once('=') {
            Some((key, val)) => (key.to_owned(), Some(val.to_owned())),
            None => (arg, None),
        };
        match flag.as_str() {
            FLAG_MODEL => {
                let raw = next_value(FLAG_MODEL, inline_value, &mut iter)?;
                if raw.is_empty() {
                    return Err(format!("argument '{FLAG_MODEL}' must not be empty"));
                }
                set_once(&mut model_path, PathBuf::from(raw), FLAG_MODEL)?;
            }
            FLAG_FAMILY => {
                let raw = next_value(FLAG_FAMILY, inline_value, &mut iter)?;
                let parsed = raw
                    .parse::<ChatTemplateFamily>()
                    .map_err(|err| err.to_string())?;
                set_once(&mut family, parsed, FLAG_FAMILY)?;
            }
            FLAG_DISABLE_THINKING => {
                let value = match inline_value {
                    Some(raw) => parse_bool(&raw, FLAG_DISABLE_THINKING)?,
                    None => true,
                };
                set_once(&mut disable_thinking, value, FLAG_DISABLE_THINKING)?;
            }
            FLAG_CONTEXT_LENGTH => {
                let raw = next_value(FLAG_CONTEXT_LENGTH, inline_value, &mut iter)?;
                let value = parse_u32(&raw, FLAG_CONTEXT_LENGTH)?;
                set_once(&mut context_length, value, FLAG_CONTEXT_LENGTH)?;
            }
            FLAG_BATCH_SIZE => {
                let raw = next_value(FLAG_BATCH_SIZE, inline_value, &mut iter)?;
                let value = parse_u32(&raw, FLAG_BATCH_SIZE)?;
                set_once(&mut batch_size, value, FLAG_BATCH_SIZE)?;
            }
            FLAG_MAX_TOKENS => {
                let raw = next_value(FLAG_MAX_TOKENS, inline_value, &mut iter)?;
                let value = parse_u32(&raw, FLAG_MAX_TOKENS)?;
                set_once(&mut max_tokens, value, FLAG_MAX_TOKENS)?;
            }
            FLAG_GPU_LAYERS => {
                let raw = next_value(FLAG_GPU_LAYERS, inline_value, &mut iter)?;
                let value = parse_u32(&raw, FLAG_GPU_LAYERS)?;
                set_once(&mut gpu_layers, value, FLAG_GPU_LAYERS)?;
            }
            FLAG_DEVICE => {
                let raw = next_value(FLAG_DEVICE, inline_value, &mut iter)?;
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    return Err(format!("argument '{FLAG_DEVICE}' must not be empty"));
                }
                set_once(&mut device, trimmed.to_owned(), FLAG_DEVICE)?;
            }
            FLAG_THREADS => {
                let raw = next_value(FLAG_THREADS, inline_value, &mut iter)?;
                let value = parse_u32(&raw, FLAG_THREADS)?;
                set_once(&mut threads, value, FLAG_THREADS)?;
            }
            FLAG_SEED => {
                let raw = next_value(FLAG_SEED, inline_value, &mut iter)?;
                let value = parse_u32(&raw, FLAG_SEED)?;
                set_once(&mut seed, value, FLAG_SEED)?;
            }
            FLAG_TEMPERATURE => {
                let raw = next_value(FLAG_TEMPERATURE, inline_value, &mut iter)?;
                let value = parse_f32(&raw, FLAG_TEMPERATURE)?;
                set_once(&mut temperature, value, FLAG_TEMPERATURE)?;
            }
            FLAG_TOP_P => {
                let raw = next_value(FLAG_TOP_P, inline_value, &mut iter)?;
                let value = parse_f32(&raw, FLAG_TOP_P)?;
                set_once(&mut top_p, value, FLAG_TOP_P)?;
            }
            FLAG_TOP_K => {
                let raw = next_value(FLAG_TOP_K, inline_value, &mut iter)?;
                let value = parse_i32(&raw, FLAG_TOP_K)?;
                set_once(&mut top_k, value, FLAG_TOP_K)?;
            }
            FLAG_REPETITION_PENALTY => {
                let raw = next_value(FLAG_REPETITION_PENALTY, inline_value, &mut iter)?;
                let value = parse_f32(&raw, FLAG_REPETITION_PENALTY)?;
                set_once(&mut repetition_penalty, value, FLAG_REPETITION_PENALTY)?;
            }
            FLAG_PRESENCE_PENALTY => {
                let raw = next_value(FLAG_PRESENCE_PENALTY, inline_value, &mut iter)?;
                let value = parse_f32(&raw, FLAG_PRESENCE_PENALTY)?;
                set_once(&mut presence_penalty, value, FLAG_PRESENCE_PENALTY)?;
            }
            FLAG_PENALTY_LAST_N => {
                let raw = next_value(FLAG_PENALTY_LAST_N, inline_value, &mut iter)?;
                let value = parse_i32(&raw, FLAG_PENALTY_LAST_N)?;
                set_once(&mut penalty_last_n, value, FLAG_PENALTY_LAST_N)?;
            }
            other => {
                return Err(format!("unknown argument '{other}'"));
            }
        }
    }

    let model_path = require(model_path, FLAG_MODEL)?;
    let family = require(family, FLAG_FAMILY)?;
    let disable_thinking = disable_thinking.unwrap_or(false);
    if disable_thinking && !family.supports_thinking_toggle() {
        return Err(format!(
            "argument '{FLAG_DISABLE_THINKING}' is not supported for family '{family}'"
        ));
    }
    let context_length = require(context_length, FLAG_CONTEXT_LENGTH)?;
    let batch_size = require(batch_size, FLAG_BATCH_SIZE)?;
    let gpu_layers = require(gpu_layers, FLAG_GPU_LAYERS)?;
    let device = require(device, FLAG_DEVICE)?;
    let threads = require(threads, FLAG_THREADS)?;

    validate_positive_i32(context_length, FLAG_CONTEXT_LENGTH)?;
    validate_positive_i32(batch_size, FLAG_BATCH_SIZE)?;
    if batch_size > context_length {
        return Err(format!(
            "argument '{FLAG_BATCH_SIZE}' ({batch_size}) must not exceed '{FLAG_CONTEXT_LENGTH}' ({context_length})"
        ));
    }
    if let Some(limit) = max_tokens {
        validate_positive_i32(limit, FLAG_MAX_TOKENS)?;
        if limit >= context_length {
            return Err(format!(
                "argument '{FLAG_MAX_TOKENS}' ({limit}) must be smaller than '{FLAG_CONTEXT_LENGTH}' ({context_length})"
            ));
        }
    }
    if i32::try_from(gpu_layers).is_err() {
        return Err(format!(
            "argument '{FLAG_GPU_LAYERS}' exceeds supported integer range"
        ));
    }
    validate_positive_i32(threads, FLAG_THREADS)?;

    if let Some(temp) = temperature
        && (!temp.is_finite() || temp < 0.0)
    {
        return Err(format!(
            "argument '{FLAG_TEMPERATURE}' must be a finite non-negative number"
        ));
    }
    if let Some(p) = top_p
        && (!p.is_finite() || p <= 0.0 || p > 1.0)
    {
        return Err(format!("argument '{FLAG_TOP_P}' must be in (0, 1]"));
    }
    if let Some(k) = top_k
        && k < 0
    {
        return Err(format!("argument '{FLAG_TOP_K}' must be zero or positive"));
    }
    if let Some(rep) = repetition_penalty
        && (!rep.is_finite() || rep < 1.0)
    {
        return Err(format!(
            "argument '{FLAG_REPETITION_PENALTY}' must be a finite number >= 1.0"
        ));
    }
    if let Some(pres) = presence_penalty
        && !pres.is_finite()
    {
        return Err(format!(
            "argument '{FLAG_PRESENCE_PENALTY}' must be a finite number"
        ));
    }
    if let Some(last_n) = penalty_last_n
        && last_n <= 0
    {
        return Err(format!(
            "argument '{FLAG_PENALTY_LAST_N}' must be greater than zero"
        ));
    }
    let uses_penalties = repetition_penalty.is_some_and(|rep| (rep - 1.0).abs() > f32::EPSILON)
        || presence_penalty.is_some_and(|pres| pres.abs() > f32::EPSILON);
    if uses_penalties && penalty_last_n.is_none() {
        return Err(format!(
            "argument '{FLAG_PENALTY_LAST_N}' is required when repetition or presence penalties are enabled"
        ));
    }

    Ok(HelperConfig {
        model_path,
        family,
        disable_thinking,
        context_length,
        batch_size,
        max_tokens,
        gpu_layers,
        device,
        threads,
        seed,
        temperature,
        top_p,
        top_k,
        repetition_penalty,
        presence_penalty,
        penalty_last_n,
    })
}

fn next_value(
    flag: &str,
    inline: Option<String>,
    iter: &mut impl Iterator<Item = String>,
) -> Result<String, String> {
    match inline {
        Some(val) => Ok(val),
        None => iter
            .next()
            .ok_or_else(|| format!("missing value for argument '{flag}'")),
    }
}

fn set_once<T>(slot: &mut Option<T>, value: T, flag: &str) -> Result<(), String> {
    if slot.is_some() {
        return Err(format!("duplicate argument '{flag}'"));
    }
    *slot = Some(value);
    Ok(())
}

fn require<T>(slot: Option<T>, flag: &str) -> Result<T, String> {
    slot.ok_or_else(|| format!("missing required argument '{flag}'"))
}

fn parse_u32(raw: &str, flag: &str) -> Result<u32, String> {
    raw.parse::<u32>()
        .map_err(|_| format!("invalid unsigned integer for '{flag}': '{raw}'"))
}

fn parse_i32(raw: &str, flag: &str) -> Result<i32, String> {
    raw.parse::<i32>()
        .map_err(|_| format!("invalid integer for '{flag}': '{raw}'"))
}

fn parse_f32(raw: &str, flag: &str) -> Result<f32, String> {
    raw.parse::<f32>()
        .map_err(|_| format!("invalid number for '{flag}': '{raw}'"))
}

fn parse_bool(raw: &str, flag: &str) -> Result<bool, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "true" => Ok(true),
        "false" => Ok(false),
        _ => Err(format!("invalid boolean for '{flag}': '{raw}'")),
    }
}

fn validate_positive_i32(value: u32, flag: &str) -> Result<(), String> {
    if value == 0 {
        return Err(format!("argument '{flag}' must be greater than zero"));
    }
    if i32::try_from(value).is_err() {
        return Err(format!("argument '{flag}' exceeds supported integer range"));
    }
    Ok(())
}

#[cfg(test)]
#[path = "args_tests.rs"]
mod tests;
