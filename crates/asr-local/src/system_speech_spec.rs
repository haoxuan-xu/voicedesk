use std::collections::{BTreeMap, BTreeSet};
use std::str::FromStr;

use dictation_types::{
    AppError, AppResult, Language, Languages, ModelDescriptor, ModelKind, ProviderId,
};

use crate::BackendSpec;
use crate::model_facts::{
    LANGUAGE_MIXING, MAX_AUDIO_SECS, SAMPLE_RATE_HZ, SUPPORTS_HOTWORDS, SUPPORTS_STREAMING,
    missing, number, optional_bool,
};

const ENGINE_ID: &str = "system-speech";

/// Prefix for engine settings mapping a language tag to a system locale identifier.
const LOCALE_PREFIX: &str = "locale.";

const LANGUAGE_MIXING_ONE: &str = "one";
const LANGUAGE_MIXING_FIRST_ONLY: &str = "first-only";
const LANGUAGE_MIXING_AUTO_DETECT_ONE: &str = "auto-detect-one";

#[derive(Debug, Clone, Copy, Default)]
pub struct SystemSpeechSpec;

impl SystemSpeechSpec {
    pub fn new() -> Self {
        Self
    }
}

impl BackendSpec for SystemSpeechSpec {
    fn engine_id(&self) -> ProviderId {
        ProviderId::new(ENGINE_ID)
    }

    fn check(&self, model: &ModelDescriptor) -> AppResult<()> {
        check_model(model)
    }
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

fn check_model(model: &ModelDescriptor) -> AppResult<()> {
    if model.kind != ModelKind::Asr {
        return Err(AppError::validation(format!(
            "model {} is not a speech recognition model",
            model.id
        )));
    }
    if model.engine.as_str() != ENGINE_ID {
        return Err(AppError::validation(format!(
            "model {} targets engine '{}', not '{ENGINE_ID}'",
            model.id, model.engine
        )));
    }
    if !model.provided_by_system {
        return Err(AppError::validation(format!(
            "model {} must be provided by the system",
            model.id
        )));
    }
    if !model.files.is_empty() {
        return Err(AppError::validation(format!(
            "model {} is provided by the system and must not list files to download",
            model.id
        )));
    }

    let _sample_rate_hz = positive_u32(model, SAMPLE_RATE_HZ)?;
    if let Some(secs) = number::<u32>(model, MAX_AUDIO_SECS)?
        && secs == 0
    {
        return Err(AppError::validation(format!(
            "model {}: the engine setting '{MAX_AUDIO_SECS}' must be greater than zero",
            model.id
        )));
    }

    let mixing = model
        .engine_setting(LANGUAGE_MIXING)
        .ok_or_else(|| missing(model, LANGUAGE_MIXING))?;
    let trimmed_mixing = mixing.trim();
    if trimmed_mixing != LANGUAGE_MIXING_ONE && trimmed_mixing != LANGUAGE_MIXING_FIRST_ONLY {
        return Err(AppError::validation(format!(
            "model {}: {LANGUAGE_MIXING} must be '{LANGUAGE_MIXING_ONE}' or \
             '{LANGUAGE_MIXING_FIRST_ONLY}', not '{trimmed_mixing}'",
            model.id,
        )));
    }

    if optional_bool(model, SUPPORTS_HOTWORDS)? {
        return Err(AppError::validation(format!(
            "model {}: {SUPPORTS_HOTWORDS} must be false for '{ENGINE_ID}'",
            model.id
        )));
    }
    let _supports_streaming = optional_bool(model, SUPPORTS_STREAMING)?;

    check_locale_mappings(model)
}

fn check_locale_mappings(model: &ModelDescriptor) -> AppResult<()> {
    let mut mapped_keys = BTreeSet::new();
    for (key, value) in &model.engine_settings {
        let Some(code) = key.strip_prefix(LOCALE_PREFIX) else {
            continue;
        };
        let tag = Language::parse(code).map_err(|err| {
            AppError::validation(format!(
                "model {}: the engine setting '{key}' does not name a language: {}",
                model.id, err.message
            ))
        })?;
        let locale = value.trim();
        if locale.is_empty() {
            return Err(AppError::validation(format!(
                "model {}: the engine setting '{key}' has an empty locale",
                model.id
            )));
        }
        Language::parse(locale).map_err(|err| {
            AppError::validation(format!(
                "model {}: the engine setting '{key}' has an invalid locale '{locale}': {}",
                model.id, err.message
            ))
        })?;
        let normalized = tag.code();
        if !mapped_keys.insert(normalized.clone()) {
            return Err(AppError::validation(format!(
                "model {}: duplicate locale mapping for '{normalized}'",
                model.id
            )));
        }
    }

    if mapped_keys.is_empty() {
        return Err(AppError::validation(format!(
            "model {} has no '{LOCALE_PREFIX}<language>' engine settings",
            model.id
        )));
    }

    if model.supported_languages.is_empty() {
        return Err(AppError::validation(format!(
            "model {} must list at least one supported language",
            model.id
        )));
    }

    for language in &model.supported_languages {
        if !lookup_keys(language)
            .iter()
            .any(|key| mapped_keys.contains(key))
        {
            return Err(AppError::validation(format!(
                "model {}: supported language '{}' has no '{LOCALE_PREFIX}' mapping in engine settings",
                model.id,
                language.code()
            )));
        }
    }

    Ok(())
}

/// Ordered from most specific to broadest without guessing a region for a bare language code.
fn lookup_keys(language: &Language) -> Vec<String> {
    let normalized = language.code();
    let has_extlang =
        normalized.split('-').count() > language.canonical().code().split('-').count();
    let primary = language.primary();
    let primary_key = if has_extlang {
        normalized.split('-').nth(1).unwrap_or(primary)
    } else {
        primary
    };

    let mut keys = Vec::new();
    let mut push_unique = |key: String| {
        if !keys.contains(&key) {
            keys.push(key);
        }
    };

    push_unique(normalized.clone());

    let heads: Vec<&str> = if primary_key == primary {
        vec![primary]
    } else {
        vec![primary, primary_key]
    };

    match (language.script_subtag(), language.region()) {
        (Some(script), Some(region)) => {
            for head in &heads {
                push_unique(format!("{head}-{script}-{region}"));
            }
            for head in &heads {
                push_unique(format!("{head}-{script}"));
            }
            for head in &heads {
                push_unique(format!("{head}-{region}"));
            }
        }
        (Some(script), None) => {
            for head in &heads {
                push_unique(format!("{head}-{script}"));
            }
        }
        (None, Some(region)) => {
            for head in &heads {
                push_unique(format!("{head}-{region}"));
            }
        }
        (None, None) => {}
    }

    push_unique(primary_key.to_owned());
    keys
}

/// Extracts normalized `locale.<language> -> <system locale>` entries from a model descriptor.
pub fn locale_mappings(model: &ModelDescriptor) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for (key, value) in &model.engine_settings {
        let Some(code) = key.strip_prefix(LOCALE_PREFIX) else {
            continue;
        };
        let Ok(tag) = Language::parse(code) else {
            continue;
        };
        let locale = value.trim();
        if locale.is_empty() {
            continue;
        }
        map.entry(tag.code()).or_insert_with(|| locale.to_owned());
    }
    map
}

/// Resolves one language tag to its configured system locale identifier, matching from most
/// specific (script/region) to broadest without guessing a region for a bare primary language.
pub fn resolve_locale_for_language(model: &ModelDescriptor, language: &Language) -> Option<String> {
    let map = locale_mappings(model);
    if map.is_empty() {
        return None;
    }
    lookup_keys(language)
        .into_iter()
        .find_map(|key| map.get(&key).cloned())
}

/// Verifies locale mappings for models with `locale.*` settings:
/// - `languageMixing = first-only`: checks only the first requested language has a mapping.
/// - `languageMixing = one`: checks every language has a mapping and all resolve to one locale.
/// - `languageMixing = auto-detect-one`: checks every language has a mapping.
///
/// Models without `locale.*` settings pass unchanged.
pub fn check_locale_variants(model: &ModelDescriptor, languages: &Languages) -> AppResult<()> {
    let map = locale_mappings(model);
    if map.is_empty() {
        return Ok(());
    }
    let mixing = model.engine_setting(LANGUAGE_MIXING).map(str::trim);
    if mixing == Some(LANGUAGE_MIXING_FIRST_ONLY) {
        let first = languages.primary();
        if lookup_keys(first)
            .into_iter()
            .any(|key| map.contains_key(&key))
        {
            return Ok(());
        }
        return Err(AppError::unsupported_language(format!(
            "model {}: language '{}' has no '{LOCALE_PREFIX}' mapping",
            model.id,
            first.code()
        )));
    }
    if !matches!(
        mixing,
        Some(LANGUAGE_MIXING_ONE | LANGUAGE_MIXING_AUTO_DETECT_ONE)
    ) {
        return Ok(());
    }

    let mut matched = Vec::new();
    for language in languages.iter() {
        let Some(locale) = lookup_keys(language)
            .into_iter()
            .find_map(|key| map.get(&key).cloned())
        else {
            return Err(AppError::unsupported_language(format!(
                "model {}: language '{}' has no '{LOCALE_PREFIX}' mapping",
                model.id,
                language.code()
            )));
        };
        if !matched.contains(&locale) {
            matched.push(locale);
        }
    }

    if mixing == Some(LANGUAGE_MIXING_ONE) && matched.len() > 1 {
        return Err(AppError::unsupported_language_variants(format!(
            "model {} supports one locale at a time; '{}' maps to multiple locales ({})",
            model.id,
            languages,
            matched.join(", ")
        )));
    }
    Ok(())
}
