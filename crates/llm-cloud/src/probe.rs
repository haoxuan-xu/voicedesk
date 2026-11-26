//! Short, non-retrying connectivity probe for user-configured HTTP chat-completions endpoints.

use std::time::Instant;

use dictation_types::{CancelToken, ErrorKind, SecretString};

use crate::config::CloudLlmConfig;
use crate::errors::classify_probe_http_error;
use crate::model_facts::normalize_chat_completions_endpoint;
use crate::transport::{HttpTransport, ProbeHttpOutcome};
use crate::wire::{decode_completion_response, encode_probe_request};

/// Specific failure reason reported by [`test_connection`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ConnectionTestFailure {
    /// The endpoint URL is malformed, uses an unsupported scheme, or embeds credentials.
    InvalidEndpoint,
    /// The remote host could not be reached or the endpoint path does not serve chat completions.
    Unreachable,
    /// Establishing the connection or waiting for the reply timed out.
    Timeout,
    /// The endpoint rejected the credentials or requires an API key.
    AuthenticationFailed,
    /// The endpoint reported that the requested model does not exist or is not loaded.
    ModelNotFound,
    /// The endpoint rate-limited the probe request.
    RateLimited,
    /// The endpoint returned an unexpected status or non-compatible response body.
    ServiceError,
    /// The caller cancelled the probe before it completed.
    Cancelled,
}

/// Parameters for a one-shot connectivity probe.
#[derive(Debug, Clone)]
pub struct ConnectionTestRequest {
    pub endpoint: String,
    pub remote_model: String,
    pub credential: Option<SecretString>,
    /// Optional `reasoning_effort` field matching what normal requests will send.
    pub reasoning_effort: Option<String>,
}

/// Outcome of [`test_connection`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectionTestOutcome {
    Ok {
        endpoint: String,
        latency_ms: u64,
    },
    Err {
        kind: ConnectionTestFailure,
        /// English diagnostic detail for logs only.
        detail: String,
        /// Concise error text extracted from a JSON error response when available.
        server_message: Option<String>,
    },
}

/// Sends a minimal non-streaming chat-completions request (without retries) using the same
/// parameters as normal requests to validate the endpoint URL, optional credential, and model.
pub fn test_connection(
    request: &ConnectionTestRequest,
    config: &CloudLlmConfig,
    cancel: &CancelToken,
) -> ConnectionTestOutcome {
    if cancel.is_cancelled() {
        return ConnectionTestOutcome::Err {
            kind: ConnectionTestFailure::Cancelled,
            detail: "connection test was cancelled".to_owned(),
            server_message: None,
        };
    }
    if let Err(err) = config.validate() {
        return ConnectionTestOutcome::Err {
            kind: ConnectionTestFailure::ServiceError,
            detail: err.message,
            server_message: None,
        };
    }
    let endpoint = match normalize_chat_completions_endpoint(&request.endpoint) {
        Ok(url) => url,
        Err(err) => {
            return ConnectionTestOutcome::Err {
                kind: ConnectionTestFailure::InvalidEndpoint,
                detail: err.message,
                server_message: None,
            };
        }
    };
    let remote_model = request.remote_model.trim();
    if remote_model.is_empty() || remote_model.chars().any(char::is_control) {
        return ConnectionTestOutcome::Err {
            kind: ConnectionTestFailure::ModelNotFound,
            detail: "remote model name must be a non-empty plain string".to_owned(),
            server_message: None,
        };
    }
    let reasoning_effort = match request.reasoning_effort.as_deref() {
        Some(raw) if raw.chars().any(char::is_control) => {
            return ConnectionTestOutcome::Err {
                kind: ConnectionTestFailure::ServiceError,
                detail: "reasoning_effort must not contain control characters".to_owned(),
                server_message: None,
            };
        }
        Some(raw) => {
            let trimmed = raw.trim();
            (!trimmed.is_empty()).then_some(trimmed)
        }
        None => None,
    };
    let body = match encode_probe_request(remote_model, reasoning_effort) {
        Ok(bytes) => bytes,
        Err(err) => {
            return ConnectionTestOutcome::Err {
                kind: ConnectionTestFailure::ServiceError,
                detail: err.message,
                server_message: None,
            };
        }
    };
    let credential = request
        .credential
        .as_ref()
        .filter(|secret| !secret.is_empty());
    let transport = match HttpTransport::new(config.for_probe()) {
        Ok(transport) => transport,
        Err(err) => {
            return ConnectionTestOutcome::Err {
                kind: ConnectionTestFailure::Unreachable,
                detail: err.message,
                server_message: None,
            };
        }
    };

    let started = Instant::now();
    match transport.probe_json(&endpoint, credential, body, cancel) {
        ProbeHttpOutcome::Response { status, body } => {
            if status.is_success() {
                match decode_completion_response(&body) {
                    Ok(_) => ConnectionTestOutcome::Ok {
                        endpoint,
                        latency_ms: u64::try_from(started.elapsed().as_millis())
                            .unwrap_or(u64::MAX),
                    },
                    Err(err) => ConnectionTestOutcome::Err {
                        kind: ConnectionTestFailure::ServiceError,
                        detail: err.message,
                        server_message: None,
                    },
                }
            } else {
                let (kind, detail, server_message) = classify_probe_http_error(status, &body);
                ConnectionTestOutcome::Err {
                    kind,
                    detail,
                    server_message,
                }
            }
        }
        ProbeHttpOutcome::Error(err) => {
            let kind = match err.kind {
                ErrorKind::Cancelled => ConnectionTestFailure::Cancelled,
                ErrorKind::Timeout => ConnectionTestFailure::Timeout,
                ErrorKind::Validation => ConnectionTestFailure::AuthenticationFailed,
                _ => ConnectionTestFailure::Unreachable,
            };
            ConnectionTestOutcome::Err {
                kind,
                detail: err.message,
                server_message: None,
            }
        }
    }
}
