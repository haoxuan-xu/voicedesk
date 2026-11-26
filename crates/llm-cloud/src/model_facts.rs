//! Remote language-model capabilities and wire parameters, read only from catalog engine settings.

use std::net::{IpAddr, Ipv6Addr};
use std::str::FromStr;

use dictation_types::{AppError, AppResult, LlmCaps, ModelDescriptor, ModelId, ModelKind};
use url::Url;

/// Wire protocol shape implemented by the remote endpoint.
pub const PROTOCOL: &str = "protocol";

/// Protocol value for a JSON chat-completions HTTP endpoint with optional SSE streaming.
pub const PROTOCOL_CHAT_COMPLETIONS_HTTP: &str = "chat-completions-http";

/// Full HTTP or HTTPS endpoint URL (or base URL) for chat completions.
pub const ENDPOINT: &str = "endpoint";

/// Key under which the API credential is stored in `SecretStore`.
pub const SECRET_KEY: &str = "secretKey";

/// Boolean flag (`"true"` / `"false"`) allowing requests without an API credential.
pub const SECRET_OPTIONAL: &str = "secretOptional";

/// Model identifier sent in the `model` field of the JSON request body.
pub const REMOTE_MODEL: &str = "remoteModel";

/// Optional context window size in tokens.
pub const MAX_CONTEXT_TOKENS: &str = "maxContextTokens";

/// Optional reasoning effort sent in the `reasoning_effort` request field.
pub const REASONING_EFFORT: &str = "reasoningEffort";

const CHAT_COMPLETIONS_SUFFIX: &str = "/chat/completions";
const DEFAULT_V1_CHAT_COMPLETIONS_PATH: &str = "/v1/chat/completions";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ProtocolKind {
    ChatCompletionsHttp,
}

impl ProtocolKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ChatCompletionsHttp => PROTOCOL_CHAT_COMPLETIONS_HTTP,
        }
    }
}

/// Validated remote language-model specification extracted from a catalog or user-defined entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudLlmSpec {
    pub protocol: ProtocolKind,
    pub endpoint: String,
    pub secret_key: Option<String>,
    pub secret_optional: bool,
    pub remote_model: String,
    pub reasoning_effort: Option<String>,
    pub caps: LlmCaps,
}

fn missing(model: &ModelDescriptor, name: &str) -> AppError {
    AppError::validation(format!("model {} has no engine setting '{name}'", model.id))
}

fn required_text(model: &ModelDescriptor, name: &str) -> AppResult<String> {
    let raw = model
        .engine_setting(name)
        .ok_or_else(|| missing(model, name))?;
    validate_plain_text(&model.id, name, raw)
}

fn optional_text(model: &ModelDescriptor, name: &str) -> AppResult<Option<String>> {
    model
        .engine_setting(name)
        .map(|raw| validate_plain_text(&model.id, name, raw))
        .transpose()
}

fn optional_bool(model: &ModelDescriptor, name: &str) -> AppResult<bool> {
    match model.engine_setting(name).map(str::trim) {
        None => Ok(false),
        Some("true") => Ok(true),
        Some("false") => Ok(false),
        Some(other) => Err(AppError::validation(format!(
            "model {}: the engine setting '{name}' must be 'true' or 'false', got '{other}'",
            model.id
        ))),
    }
}

fn validate_plain_text(model_id: &ModelId, name: &str, raw: &str) -> AppResult<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return Err(AppError::validation(format!(
            "model {model_id}: the engine setting '{name}' must be a non-empty plain string"
        )));
    }
    Ok(trimmed.to_owned())
}

fn optional_number<T: FromStr>(model: &ModelDescriptor, name: &str) -> AppResult<Option<T>> {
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

/// Validates and normalizes an HTTP/HTTPS base URL or full chat-completions endpoint URL.
///
/// Embedded credentials (`user:pass@host`) are rejected so secrets are never stored in URLs.
/// Paths already ending with `/chat/completions` are kept; empty/root paths receive
/// `/v1/chat/completions`; other path prefixes receive `/chat/completions`.
pub fn normalize_chat_completions_endpoint(raw: &str) -> AppResult<String> {
    if raw.chars().any(char::is_control) {
        return Err(AppError::validation(
            "endpoint must be a non-empty plain URL",
        ));
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppError::validation(
            "endpoint must be a non-empty plain URL",
        ));
    }
    let mut parsed = Url::parse(trimmed)
        .map_err(|err| AppError::validation(format!("endpoint is not a valid URL: {err}")))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(AppError::validation(
            "endpoint must use the http:// or https:// scheme",
        ));
    }
    if parsed.host_str().is_none() {
        return Err(AppError::validation("endpoint must include a host"));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(AppError::validation(
            "endpoint must not embed credentials in the URL",
        ));
    }
    parsed.set_fragment(None);
    let path = parsed.path().trim_end_matches('/');
    let normalized_path = if path.is_empty() {
        DEFAULT_V1_CHAT_COMPLETIONS_PATH.to_owned()
    } else if path.ends_with(CHAT_COMPLETIONS_SUFFIX) {
        path.to_owned()
    } else {
        format!("{path}{CHAT_COMPLETIONS_SUFFIX}")
    };
    parsed.set_path(&normalized_path);
    Ok(parsed.into())
}

/// Returns whether `url` targets a loopback host (`localhost`, `*.localhost`, `127.0.0.0/8`, `::1`).
pub fn is_loopback_endpoint(url: &str) -> bool {
    Url::parse(url)
        .ok()
        .and_then(|parsed| parsed.host_str().map(is_loopback_host))
        .unwrap_or(false)
}

fn is_loopback_host(host: &str) -> bool {
    if let Some(ipv6) = host.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        return ipv6.parse::<Ipv6Addr>().is_ok_and(|ip| {
            ip.is_loopback() || ip.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback())
        });
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        return match ip {
            IpAddr::V4(v4) => v4.is_loopback(),
            IpAddr::V6(v6) => {
                v6.is_loopback() || v6.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback())
            }
        };
    }
    let name = host.strip_suffix('.').unwrap_or(host);
    name.eq_ignore_ascii_case("localhost")
        || name.rsplit_once('.').is_some_and(|(prefix, suffix)| {
            !prefix.is_empty() && suffix.eq_ignore_ascii_case("localhost")
        })
}

pub fn capabilities_of(model: &ModelDescriptor) -> AppResult<LlmCaps> {
    if model.kind != ModelKind::Llm {
        return Err(AppError::validation(format!(
            "model {} is not a language model",
            model.id
        )));
    }
    if !model.runs_in_cloud {
        return Err(AppError::validation(format!(
            "model {} is not marked as running in the cloud",
            model.id
        )));
    }
    let mut caps = LlmCaps::new(false, true);
    caps.max_context_tokens = optional_number(model, MAX_CONTEXT_TOKENS)?;
    caps.validate()?;
    Ok(caps)
}

pub fn parse_model_spec(model: &ModelDescriptor) -> AppResult<CloudLlmSpec> {
    model.validate()?;
    let caps = capabilities_of(model)?;
    let protocol_name = required_text(model, PROTOCOL)?;
    let protocol = match protocol_name.as_str() {
        PROTOCOL_CHAT_COMPLETIONS_HTTP => ProtocolKind::ChatCompletionsHttp,
        other => {
            return Err(AppError::validation(format!(
                "model {}: unsupported cloud LLM protocol '{other}'",
                model.id
            )));
        }
    };
    let raw_endpoint = required_text(model, ENDPOINT)?;
    let endpoint = normalize_chat_completions_endpoint(&raw_endpoint).map_err(|err| {
        AppError::validation(format!("model {}: {}: {}", model.id, ENDPOINT, err.message))
    })?;
    let secret_optional = optional_bool(model, SECRET_OPTIONAL)?;
    let secret_key = if secret_optional {
        optional_text(model, SECRET_KEY)?
    } else {
        Some(required_text(model, SECRET_KEY)?)
    };
    let remote_model = required_text(model, REMOTE_MODEL)?;
    let reasoning_effort = optional_text(model, REASONING_EFFORT)?;
    Ok(CloudLlmSpec {
        protocol,
        endpoint,
        secret_key,
        secret_optional,
        remote_model,
        reasoning_effort,
        caps,
    })
}
