//! Remote HTTP and in-band error parsing and connectivity-probe error classification.

use dictation_types::AppError;
use reqwest::StatusCode;
use serde::Deserialize;

use crate::probe::ConnectionTestFailure;

#[derive(Deserialize)]
#[serde(untagged)]
pub(crate) enum WireErrorCode {
    Text(String),
    Signed(i64),
    Unsigned(u64),
}

impl WireErrorCode {
    fn as_clean_string(&self) -> Option<String> {
        match self {
            Self::Text(text) => clean_text(Some(text.as_str())),
            Self::Signed(num) => Some(num.to_string()),
            Self::Unsigned(num) => Some(num.to_string()),
        }
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(crate) enum WireErrorField {
    Object(WireErrorDetail),
    Text(String),
}

#[derive(Deserialize)]
pub(crate) struct WireErrorDetail {
    #[serde(default)]
    message: Option<String>,
    #[serde(default, rename = "type")]
    error_type: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    param: Option<String>,
    #[serde(default)]
    code: Option<WireErrorCode>,
}

#[derive(Deserialize)]
struct ErrorEnvelope {
    #[serde(default)]
    error: Option<WireErrorField>,
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    code: Option<WireErrorCode>,
}

struct ParsedErrorDetails {
    code: Option<String>,
    error_type: Option<String>,
    status_text: Option<String>,
    param: Option<String>,
    message: Option<String>,
}

impl ErrorEnvelope {
    fn from_field(error: WireErrorField) -> Self {
        Self {
            error: Some(error),
            message: None,
            status: None,
            code: None,
        }
    }

    fn details(&self) -> ParsedErrorDetails {
        match &self.error {
            Some(WireErrorField::Object(obj)) => ParsedErrorDetails {
                code: obj.code.as_ref().and_then(WireErrorCode::as_clean_string),
                error_type: clean_text(obj.error_type.as_deref()),
                status_text: clean_text(obj.status.as_deref()),
                param: clean_text(obj.param.as_deref()),
                message: clean_text(obj.message.as_deref()),
            },
            Some(WireErrorField::Text(text)) => ParsedErrorDetails {
                code: self.code.as_ref().and_then(WireErrorCode::as_clean_string),
                error_type: None,
                status_text: clean_text(self.status.as_deref()),
                param: None,
                message: clean_text(Some(text.as_str())),
            },
            None => ParsedErrorDetails {
                code: self.code.as_ref().and_then(WireErrorCode::as_clean_string),
                error_type: None,
                status_text: clean_text(self.status.as_deref()),
                param: None,
                message: clean_text(self.message.as_deref()),
            },
        }
    }

    fn summary(&self) -> Option<String> {
        let details = self.details();
        let code = details.code.or(details.error_type).or(details.status_text);
        match (code, details.message) {
            (Some(code), Some(detail)) => Some(format!("({code}): {detail}")),
            (Some(code), None) => Some(format!("({code})")),
            (None, Some(detail)) => Some(format!(": {detail}")),
            (None, None) => None,
        }
    }
}

fn parse_error_envelope(body: &[u8]) -> Option<ErrorEnvelope> {
    let value: serde_json::Value = serde_json::from_slice(body).ok()?;
    let target = match value {
        serde_json::Value::Object(_) => value,
        serde_json::Value::Array(mut items) => items.drain(..).find(|item| item.is_object())?,
        _ => return None,
    };
    let envelope: ErrorEnvelope = serde_json::from_value(target).ok()?;
    if envelope.error.is_some()
        || envelope.message.is_some()
        || envelope.code.is_some()
        || envelope.status.is_some()
    {
        Some(envelope)
    } else {
        None
    }
}

pub(crate) fn clean_text(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|text| !text.is_empty())
        .map(ToOwned::to_owned)
}

pub(crate) fn map_http_error(status: StatusCode, body: &[u8]) -> AppError {
    let mut message = format!("cloud LLM request failed with HTTP {status}");
    if let Some(envelope) = parse_error_envelope(body)
        && let Some(summary) = envelope.summary()
    {
        message.push(' ');
        message.push_str(&summary);
    }
    match status {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
            AppError::authentication_failed(message)
        }
        StatusCode::TOO_MANY_REQUESTS => AppError::rate_limited(message),
        StatusCode::REQUEST_TIMEOUT | StatusCode::GATEWAY_TIMEOUT => AppError::timeout(message),
        s if s.is_client_error() => AppError::llm(message).with_retryable(false),
        s if s.is_server_error() => AppError::llm(message).with_retryable(true),
        _ => AppError::network(message),
    }
}

pub(crate) fn map_in_band_error(error: WireErrorField) -> AppError {
    let envelope = ErrorEnvelope::from_field(error);
    let summary = envelope
        .summary()
        .unwrap_or_else(|| ": remote service reported an error".to_owned());
    AppError::llm(format!("cloud LLM service error {summary}")).with_retryable(false)
}

/// Maps a non-2xx HTTP probe response to a specific connectivity-test failure category, a log
/// diagnostic string, and the concise remote error message when the response carries one.
pub(crate) fn classify_probe_http_error(
    status: StatusCode,
    body: &[u8],
) -> (ConnectionTestFailure, String, Option<String>) {
    let envelope = parse_error_envelope(body);
    let mut detail = format!("probe failed with HTTP {status}");
    if let Some(summary) = envelope.as_ref().and_then(ErrorEnvelope::summary) {
        detail.push(' ');
        detail.push_str(&summary);
    }
    let details = envelope.as_ref().map(ErrorEnvelope::details);
    let server_message = details
        .as_ref()
        .and_then(|parsed| parsed.message.as_deref())
        .map(collapse_whitespace)
        .filter(|text| !text.is_empty());
    let raw_text = std::str::from_utf8(body).ok();

    let kind = match status {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
            ConnectionTestFailure::AuthenticationFailed
        }
        StatusCode::TOO_MANY_REQUESTS => ConnectionTestFailure::RateLimited,
        StatusCode::REQUEST_TIMEOUT | StatusCode::GATEWAY_TIMEOUT => ConnectionTestFailure::Timeout,
        StatusCode::METHOD_NOT_ALLOWED => ConnectionTestFailure::Unreachable,
        StatusCode::NOT_FOUND => {
            if is_model_not_found(details.as_ref(), raw_text, true) {
                ConnectionTestFailure::ModelNotFound
            } else {
                ConnectionTestFailure::Unreachable
            }
        }
        StatusCode::BAD_REQUEST | StatusCode::UNPROCESSABLE_ENTITY => {
            if is_auth_error(details.as_ref()) {
                ConnectionTestFailure::AuthenticationFailed
            } else if is_model_not_found(details.as_ref(), raw_text, false) {
                ConnectionTestFailure::ModelNotFound
            } else {
                ConnectionTestFailure::ServiceError
            }
        }
        _ => ConnectionTestFailure::ServiceError,
    };
    (kind, detail, server_message)
}

fn collapse_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn is_parameter_error(details: &ParsedErrorDetails) -> bool {
    if details
        .param
        .as_deref()
        .is_some_and(|param| !param.eq_ignore_ascii_case("model"))
    {
        return true;
    }
    let code_matches = [&details.code, &details.error_type]
        .into_iter()
        .flatten()
        .any(|tag| {
            matches!(
                tag.to_ascii_lowercase().as_str(),
                "unsupported_parameter"
                    | "unknown_parameter"
                    | "invalid_parameter"
                    | "unrecognized_request_argument"
            )
        });
    if code_matches {
        return true;
    }
    details.message.as_deref().is_some_and(|msg| {
        let lower = msg.to_ascii_lowercase();
        [
            "unsupported parameter",
            "unknown parameter",
            "unrecognized request argument",
            "not supported with this model",
            "not supported for this model",
            "not available for this model",
        ]
        .iter()
        .any(|phrase| lower.contains(phrase))
    })
}

fn is_auth_error(details: Option<&ParsedErrorDetails>) -> bool {
    let Some(details) = details else {
        return false;
    };
    let code_matches = [&details.code, &details.error_type, &details.status_text]
        .into_iter()
        .flatten()
        .any(|tag| {
            matches!(
                tag.to_ascii_lowercase().as_str(),
                "invalid_api_key"
                    | "api_key_invalid"
                    | "authentication_error"
                    | "unauthorized"
                    | "permission_denied"
                    | "unauthenticated"
            )
        });
    if code_matches {
        return true;
    }
    details.message.as_deref().is_some_and(|msg| {
        let lower = msg.to_ascii_lowercase();
        [
            "api key not valid",
            "invalid api key",
            "incorrect api key",
            "missing api key",
            "api key is required",
            "invalid authentication",
            "authentication failed",
        ]
        .iter()
        .any(|phrase| lower.contains(phrase))
    })
}

fn is_model_not_found(
    details: Option<&ParsedErrorDetails>,
    raw_text: Option<&str>,
    is_http_not_found: bool,
) -> bool {
    if let Some(details) = details {
        if is_parameter_error(details) {
            return false;
        }
        let code_matches = [&details.code, &details.error_type]
            .into_iter()
            .flatten()
            .any(|tag| {
                matches!(
                    tag.to_ascii_lowercase().as_str(),
                    "model_not_found" | "invalid_model" | "no_such_model" | "unknown_model"
                )
            });
        if code_matches {
            return true;
        }
        if let Some(msg) = details.message.as_deref()
            && text_mentions_missing_model(msg)
        {
            return true;
        }
        if is_http_not_found
            && details
                .status_text
                .as_deref()
                .is_some_and(|status| status.eq_ignore_ascii_case("not_found"))
            && details
                .message
                .as_deref()
                .is_some_and(|msg| msg.to_ascii_lowercase().contains("model"))
        {
            return true;
        }
    }
    is_http_not_found && raw_text.is_some_and(text_mentions_missing_model)
}

fn text_mentions_missing_model(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    if !lower.contains("model") {
        return false;
    }
    [
        "not found",
        "does not exist",
        "not exist",
        "unknown model",
        "invalid model",
        "no such model",
        "not loaded",
        "no models loaded",
        "pulling it first",
    ]
    .iter()
    .any(|phrase| lower.contains(phrase))
}
