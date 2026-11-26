//! Remote model capabilities and wire parameters, read only from catalog engine settings.

use std::str::FromStr;

use dictation_types::{
    AppError, AppResult, AsrCaps, CloudAsrProviderDescriptor, Language, LanguageMixing, Languages,
    ModelDescriptor, ModelKind,
};
use url::Url;

/// Wire protocol shape implemented by the remote endpoint.
pub const PROTOCOL: &str = "protocol";

/// Protocol value for a WebSocket service that streams final and provisional tokens.
pub const PROTOCOL_TOKEN_STREAM_WS: &str = "token-stream-ws";

/// Protocol value for a WebSocket service configured via URL query parameters that streams
/// channel transcript results.
pub const PROTOCOL_QUERY_STREAM_WS: &str = "query-stream-ws";

/// Protocol value for a duplex task WebSocket service with explicit task start and finish events.
pub const PROTOCOL_TASK_DUPLEX_WS: &str = "task-duplex-ws";

/// Full WebSocket URL (`ws://` or `wss://`).
pub const ENDPOINT: &str = "endpoint";

/// Key under which the API credential is stored in `SecretStore`.
pub const SECRET_KEY: &str = "secretKey";

/// Model identifier sent to the remote service in the start request.
pub const REMOTE_MODEL: &str = "remoteModel";

/// Raw PCM encoding name sent to the remote service (for example `pcm_s16le`).
pub const AUDIO_FORMAT: &str = "audioFormat";

/// In Hz.
pub const SAMPLE_RATE_HZ: &str = "sampleRateHz";

/// In seconds. Optional.
pub const MAX_AUDIO_SECS: &str = "maxAudioSecs";

/// `one` (must be told which), `first-only` (uses only the first listed language),
/// `auto-detect-one` (one per utterance, detected) or `mixed` (languages may alternate within an
/// utterance).
pub const LANGUAGE_MIXING: &str = "languageMixing";

/// How many languages a `mixed` model can mix. Optional.
pub const MAX_MIXED_LANGUAGES: &str = "maxMixedLanguages";

/// `true` or `false`; absent means false.
pub const SUPPORTS_HOTWORDS: &str = "supportsHotwords";

/// `true` or `false`; absent means false.
pub const SUPPORTS_PER_SEGMENT_LANGUAGE: &str = "supportsPerSegmentLanguage";

/// `true` or `false`; absent leaves strict language restriction unset in the start request.
pub const LANGUAGE_HINTS_STRICT: &str = "languageHintsStrict";

/// Optional character budget for custom dictionary terms sent in the start request.
pub const MAX_CONTEXT_CHARS: &str = "maxContextChars";

/// Optional term count limit for custom dictionary terms sent in the start request.
pub const MAX_CONTEXT_TERMS: &str = "maxContextTerms";

/// `true` or `false`; absent omits the punctuation query flag from the request.
pub const PUNCTUATE: &str = "punctuate";

/// `true` or `false`; absent omits the smart formatting query flag from the request.
pub const SMART_FORMAT: &str = "smartFormat";

/// Optional per-language wire code override, for example `languageCode.fil = tl`.
pub const LANGUAGE_CODE_PREFIX: &str = "languageCode.";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProtocolKind {
    TokenStreamWs,
    QueryStreamWs,
    TaskDuplexWs,
}

impl ProtocolKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::TokenStreamWs => PROTOCOL_TOKEN_STREAM_WS,
            Self::QueryStreamWs => PROTOCOL_QUERY_STREAM_WS,
            Self::TaskDuplexWs => PROTOCOL_TASK_DUPLEX_WS,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AudioEncoding {
    PcmS16Le,
    PcmS16Be,
    PcmF32Le,
    PcmF32Be,
}

impl AudioEncoding {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PcmS16Le => "pcm_s16le",
            Self::PcmS16Be => "pcm_s16be",
            Self::PcmF32Le => "pcm_f32le",
            Self::PcmF32Be => "pcm_f32be",
        }
    }

    pub fn bytes_per_sample(self) -> usize {
        match self {
            Self::PcmS16Le | Self::PcmS16Be => std::mem::size_of::<i16>(),
            Self::PcmF32Le | Self::PcmF32Be => std::mem::size_of::<f32>(),
        }
    }
}

impl FromStr for AudioEncoding {
    type Err = AppError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim() {
            "pcm_s16le" => Ok(Self::PcmS16Le),
            "pcm_s16be" => Ok(Self::PcmS16Be),
            "pcm_f32le" => Ok(Self::PcmF32Le),
            "pcm_f32be" => Ok(Self::PcmF32Be),
            other => Err(AppError::validation(format!(
                "unsupported raw PCM audioFormat '{other}'"
            ))),
        }
    }
}

/// Optional per-language wire code overrides from `languageCode.<tag>` settings.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LanguageCodes {
    overrides: Vec<(Language, String)>,
}

impl LanguageCodes {
    pub fn of(model: &ModelDescriptor) -> AppResult<Self> {
        let mut overrides = Vec::new();
        for (setting, value) in &model.engine_settings {
            let Some(tag) = setting.strip_prefix(LANGUAGE_CODE_PREFIX) else {
                continue;
            };
            let language = Language::parse(tag).map_err(|err| {
                AppError::validation(format!(
                    "model {}: the engine setting '{setting}' does not name a language: {}",
                    model.id, err.message
                ))
            })?;
            let code = value.trim();
            if code.is_empty() {
                return Err(AppError::validation(format!(
                    "model {}: the engine setting '{setting}' must not be empty",
                    model.id
                )));
            }
            overrides.push((language, code.to_owned()));
        }
        Ok(Self { overrides })
    }

    /// Maps `languages` to deduplicated wire codes in preference order.
    pub fn hint_codes(&self, languages: &Languages) -> Vec<String> {
        let mut hints = Vec::with_capacity(languages.len());
        for language in languages {
            let code = self.code_for(language);
            if !hints.iter().any(|existing| existing == code) {
                hints.push(code.to_owned());
            }
        }
        hints
    }

    fn code_for<'a>(&'a self, language: &'a Language) -> &'a str {
        let canonical = language.canonical_primary();
        self.overrides
            .iter()
            .find(|(entry, _)| entry == language)
            .or_else(|| {
                self.overrides
                    .iter()
                    .find(|(entry, _)| entry.canonical_primary() == canonical)
            })
            .map_or(canonical, |(_, code)| code.as_str())
    }
}

/// Validated remote streaming specification extracted from a catalog entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudModelSpec {
    pub protocol: ProtocolKind,
    pub endpoint: String,
    pub secret_key: String,
    pub remote_model: String,
    pub audio_encoding: AudioEncoding,
    pub language_hints_strict: Option<bool>,
    pub max_context_chars: Option<usize>,
    pub max_context_terms: Option<usize>,
    pub punctuate: Option<bool>,
    pub smart_format: Option<bool>,
    pub language_codes: LanguageCodes,
    pub caps: AsrCaps,
}

fn missing(model: &ModelDescriptor, name: &str) -> AppError {
    AppError::validation(format!("model {} has no engine setting '{name}'", model.id))
}

fn required_text(model: &ModelDescriptor, name: &str) -> AppResult<String> {
    let raw = model
        .engine_setting(name)
        .ok_or_else(|| missing(model, name))?;
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return Err(AppError::validation(format!(
            "model {}: the engine setting '{name}' must be a non-empty plain string",
            model.id
        )));
    }
    Ok(trimmed.to_owned())
}

fn optional_bool(model: &ModelDescriptor, name: &str) -> AppResult<Option<bool>> {
    match model.engine_setting(name).map(str::trim) {
        None => Ok(None),
        Some("false") => Ok(Some(false)),
        Some("true") => Ok(Some(true)),
        Some(other) => Err(AppError::validation(format!(
            "model {}: {name} must be true or false, not '{other}'",
            model.id
        ))),
    }
}

pub fn number<T: FromStr>(model: &ModelDescriptor, name: &str) -> AppResult<Option<T>> {
    model
        .engine_setting(name)
        .map(|text| {
            text.trim().parse::<T>().map_err(|_| {
                AppError::validation(format!(
                    "model {}: the engine setting '{name}' is not a usable number: '{text}'",
                    model.id
                ))
            })
        })
        .transpose()
}

pub fn capabilities_of(model: &ModelDescriptor) -> AppResult<AsrCaps> {
    if model.kind != ModelKind::Asr {
        return Err(AppError::validation(format!(
            "model {} is not a speech recognition model",
            model.id
        )));
    }
    let sample_rate_hz: u32 =
        number(model, SAMPLE_RATE_HZ)?.ok_or_else(|| missing(model, SAMPLE_RATE_HZ))?;
    let mut caps = AsrCaps::new(model.supported_languages.clone(), sample_rate_hz, false);
    caps.supports_streaming = true;
    caps.supports_batch = true;
    caps.max_duration_secs = number(model, MAX_AUDIO_SECS)?;
    let mixing = model
        .engine_setting(LANGUAGE_MIXING)
        .ok_or_else(|| missing(model, LANGUAGE_MIXING))?;
    caps.language_mixing = match mixing.trim() {
        "one" => LanguageMixing::OnePerUtterance,
        "first-only" => LanguageMixing::FirstOnly,
        "auto-detect-one" => LanguageMixing::AutoDetectOne,
        "mixed" => LanguageMixing::Mixed {
            max_languages: number(model, MAX_MIXED_LANGUAGES)?,
        },
        other => {
            return Err(AppError::validation(format!(
                "model {}: unknown {LANGUAGE_MIXING} '{other}'",
                model.id
            )));
        }
    };
    caps.supports_hotwords = optional_bool(model, SUPPORTS_HOTWORDS)?.unwrap_or(false);
    caps.supports_per_segment_language =
        optional_bool(model, SUPPORTS_PER_SEGMENT_LANGUAGE)?.unwrap_or(false);
    caps.validate()?;
    Ok(caps)
}

pub fn provider_capabilities_of(provider: &CloudAsrProviderDescriptor) -> AppResult<AsrCaps> {
    let descriptor = provider.sample_model_descriptor()?;
    capabilities_of(&descriptor)
}

/// Validates a provider catalog definition and every declared endpoint (default and regional)
/// against the wire-protocol requirements.
pub fn validate_provider(provider: &CloudAsrProviderDescriptor) -> AppResult<CloudModelSpec> {
    provider.validate()?;
    let sample = provider.sample_model_descriptor()?;
    let spec = parse_model_spec(&sample)?;
    for region in &provider.regions {
        let regional = provider.to_model_descriptor(
            provider
                .preset_models
                .first()
                .map(String::as_str)
                .unwrap_or("sample-model"),
            Some(&region.id),
            None,
        )?;
        parse_model_spec(&regional)?;
    }
    Ok(spec)
}

pub fn parse_model_spec(model: &ModelDescriptor) -> AppResult<CloudModelSpec> {
    model.validate()?;
    let caps = capabilities_of(model)?;
    let protocol_name = required_text(model, PROTOCOL)?;
    let protocol = match protocol_name.as_str() {
        PROTOCOL_TOKEN_STREAM_WS => ProtocolKind::TokenStreamWs,
        PROTOCOL_QUERY_STREAM_WS => ProtocolKind::QueryStreamWs,
        PROTOCOL_TASK_DUPLEX_WS => ProtocolKind::TaskDuplexWs,
        other => {
            return Err(AppError::validation(format!(
                "model {}: unsupported cloud protocol '{other}'",
                model.id
            )));
        }
    };
    let endpoint = required_text(model, ENDPOINT)?;
    validate_websocket_endpoint(&model.id, &endpoint)?;
    let secret_key = required_text(model, SECRET_KEY)?;
    let remote_model = required_text(model, REMOTE_MODEL)?;
    let audio_format_text = required_text(model, AUDIO_FORMAT)?;
    let audio_encoding = AudioEncoding::from_str(&audio_format_text)
        .map_err(|err| AppError::validation(format!("model {}: {}", model.id, err.message)))?;
    validate_protocol_audio_encoding(&model.id, protocol, audio_encoding)?;
    let language_hints_strict = optional_bool(model, LANGUAGE_HINTS_STRICT)?;
    let max_context_chars: Option<usize> = number(model, MAX_CONTEXT_CHARS)?;
    if max_context_chars == Some(0) {
        return Err(AppError::validation(format!(
            "model {}: {MAX_CONTEXT_CHARS} must be greater than zero when specified",
            model.id
        )));
    }
    let max_context_terms: Option<usize> = number(model, MAX_CONTEXT_TERMS)?;
    if max_context_terms == Some(0) {
        return Err(AppError::validation(format!(
            "model {}: {MAX_CONTEXT_TERMS} must be greater than zero when specified",
            model.id
        )));
    }
    let punctuate = optional_bool(model, PUNCTUATE)?;
    let smart_format = optional_bool(model, SMART_FORMAT)?;
    let language_codes = LanguageCodes::of(model)?;
    Ok(CloudModelSpec {
        protocol,
        endpoint,
        secret_key,
        remote_model,
        audio_encoding,
        language_hints_strict,
        max_context_chars,
        max_context_terms,
        punctuate,
        smart_format,
        language_codes,
        caps,
    })
}

fn validate_protocol_audio_encoding(
    model_id: &dictation_types::ModelId,
    protocol: ProtocolKind,
    encoding: AudioEncoding,
) -> AppResult<()> {
    let supported = match protocol {
        ProtocolKind::TokenStreamWs => true,
        ProtocolKind::QueryStreamWs => {
            matches!(encoding, AudioEncoding::PcmS16Le | AudioEncoding::PcmF32Le)
        }
        ProtocolKind::TaskDuplexWs => matches!(encoding, AudioEncoding::PcmS16Le),
    };
    if supported {
        Ok(())
    } else {
        Err(AppError::validation(format!(
            "model {model_id}: protocol '{}' does not support audioFormat '{}'",
            protocol.as_str(),
            encoding.as_str()
        )))
    }
}

fn validate_websocket_endpoint(
    model_id: &dictation_types::ModelId,
    endpoint: &str,
) -> AppResult<()> {
    let parsed = Url::parse(endpoint).map_err(|err| {
        AppError::validation(format!(
            "model {model_id}: {ENDPOINT} is not a valid URL: {err}"
        ))
    })?;
    if !matches!(parsed.scheme(), "ws" | "wss") {
        return Err(AppError::validation(format!(
            "model {model_id}: {ENDPOINT} must use the ws:// or wss:// scheme"
        )));
    }
    if parsed.host_str().is_none() {
        return Err(AppError::validation(format!(
            "model {model_id}: {ENDPOINT} must include a host"
        )));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(AppError::validation(format!(
            "model {model_id}: {ENDPOINT} must not embed credentials"
        )));
    }
    Ok(())
}
