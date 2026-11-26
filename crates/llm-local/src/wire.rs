//! Line-delimited JSON wire protocol between the host application and a local language-model
//! helper subprocess.
//!
//! External helper programs (implemented in any language) should follow this specification
//! verbatim.
//!
//! # Transport and Framing
//!
//! - The host launches the helper with piped `stdin` and `stdout`, and inherited `stderr`.
//! - Diagnostic logs from the helper should be written to `stderr`.
//! - **Host to helper (`stdin`)**: one UTF-8 JSON object per line, terminated by `\n`, flushed
//!   after every line. No prefix is used on `stdin`.
//! - **Helper to host (`stdout`)**: one UTF-8 JSON object per line, prefixed with the exact ASCII
//!   marker [`REPLY_PREFIX`] (`"llm-local-reply "`), terminated by `\n`, and flushed after every
//!   line.
//! - Any bytes written to `stdout` without [`REPLY_PREFIX`] (including non-UTF-8 output from
//!   native libraries) are treated as stray chatter and forwarded to the host's `stderr`. If
//!   chatter without a trailing newline precedes [`REPLY_PREFIX`] on the same line, only the
//!   bytes following the first [`REPLY_PREFIX`] are parsed as UTF-8 JSON.
//! - Trailing `\r` and `\n` bytes are stripped before parsing.
//!
//! # Session Lifecycle
//!
//! 1. Immediately after spawning the helper, the host sends a `hello` request carrying its
//!    [`PROTOCOL_VERSION`].
//! 2. The helper must respond with a `hello` reply carrying its own `protocolVersion` (or an
//!    `error` reply with `kind: "unsupported"` if it refuses the host's version). If the version
//!    does not match [`PROTOCOL_VERSION`], the host terminates the helper and reports an
//!    unsupported-operation error.
//! 3. After a successful handshake, the helper loops reading one request line at a time from
//!    `stdin` and writing the corresponding reply line(s) to `stdout`:
//!    - `checkAvailability` produces exactly one `availability` (or `error`) reply.
//!    - `complete` produces zero or more `chunk` replies followed by one terminating `done` (or
//!      `error`) reply.
//! 4. After answering a request (`availability`, `done`, or `error`), the helper remains alive
//!    waiting for the next request line so loaded weights or runtimes can be reused across calls.
//! 5. When `stdin` reaches EOF, the helper should exit cleanly with status `0`.
//! 6. Cancellation and timeouts are enforced by terminating the helper process; helpers do not
//!    need to implement mid-stream cancellation requests.
//!
//! # Naming Conventions
//!
//! Every message is a flat JSON object with a `"type"` discriminator field. All field names and
//! enum values use `camelCase`. Optional fields may be omitted or set to `null`. Unknown fields
//! are rejected (except during handshake version detection, where a mismatched `protocolVersion`
//! is reported as an unsupported version even if the newer version added extra fields).
//!
//! # Requests (`stdin`)
//!
//! ## `hello`
//!
//! ```json
//! {"type":"hello","protocolVersion":1}
//! ```
//!
//! ## `checkAvailability`
//!
//! ```json
//! {"type":"checkAvailability"}
//! ```
//!
//! ## `complete`
//!
//! ```json
//! {
//!   "type": "complete",
//!   "modelId": "optional-model-id",
//!   "messages": [
//!     {"role": "system", "content": "Fix spelling mistakes only."},
//!     {"role": "user", "content": "teh quick brown fox"}
//!   ],
//!   "temperature": 0.2,
//!   "maxTokens": 256,
//!   "stream": true
//! }
//! ```
//!
//! - `modelId`, `temperature`, `maxTokens`, and `stream` are optional and omitted when unset.
//! - `messages[].role` is one of `"system"`, `"user"`, `"assistant"`.
//! - Regardless of `stream`, the helper always emits zero or more `chunk` replies terminated by
//!   `done` (or `error`). When `stream` is `false`, the helper may emit a single `chunk` followed
//!   by `done`.
//!
//! # Replies (`stdout`, each prefixed with `llm-local-reply `)
//!
//! ## `hello`
//!
//! ```text
//! llm-local-reply {"type":"hello","protocolVersion":1}
//! ```
//!
//! ## `availability`
//!
//! When available:
//!
//! ```text
//! llm-local-reply {"type":"availability","available":true}
//! ```
//!
//! When unavailable:
//!
//! ```text
//! llm-local-reply {"type":"availability","available":false,"reason":"featureDisabled","detail":"system language model is disabled"}
//! ```
//!
//! - `reason` is required when `available` is `false` and must be omitted (or `null`) when
//!   `available` is `true`.
//! - Valid `reason` values:
//!   - `"unsupportedOsVersion"` — operating system version is below the helper's minimum.
//!   - `"featureDisabled"` — required system capability or user setting is turned off.
//!   - `"unsupportedHardware"` — hardware cannot run the model.
//!   - `"modelNotReady"` — model assets are not downloaded, prepared, or ready yet.
//!   - `"other"` — any other unavailability cause.
//! - `detail` is an optional English diagnostic string for logs only (never shown directly to
//!   end users).
//!
//! ## `chunk`
//!
//! ```text
//! llm-local-reply {"type":"chunk","delta":"the quick "}
//! ```
//!
//! Text deltas are concatenated verbatim in arrival order without inserting separators.
//!
//! ## `done`
//!
//! Without usage:
//!
//! ```text
//! llm-local-reply {"type":"done"}
//! ```
//!
//! With usage:
//!
//! ```text
//! llm-local-reply {"type":"done","usage":{"promptTokens":18,"completionTokens":6,"totalTokens":24}}
//! ```
//!
//! `usage` is optional. Inside `usage`, `totalTokens` is optional; when omitted or `null`, the
//! host computes `promptTokens.saturating_add(completionTokens)`.
//! `truncated` is optional; when `true`, generation stopped at the output token limit rather than
//! a natural end-of-generation token.
//!
//! ## `error`
//!
//! ```text
//! llm-local-reply {"type":"error","kind":"llmEngine","message":"context window exceeded","retryable":false}
//! ```
//!
//! - `kind` is a non-empty camelCase error category matching `ErrorKind` (for example
//!   `"validation"`, `"notFound"`, `"permissionDenied"`, `"llmEngine"`, `"modelStore"`,
//!   `"network"`, `"rateLimited"`, `"timeout"`, `"cancelled"`, `"unsupported"`, `"internal"`).
//!   Any other non-empty string maps to `ErrorKind::Custom(kind)`.
//! - `message` is an English diagnostic description for logs.
//! - `retryable` is optional; when omitted or `null`, the host uses the default retryability for
//!   `kind`.

use std::io::{self, BufRead, Write};

use dictation_types::{
    AppError, AppResult, ErrorKind, LlmMessage, LlmRequest, LlmRole, TokenUsage,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Current wire protocol version spoken by this package.
pub const PROTOCOL_VERSION: u32 = 1;

/// Exact ASCII prefix that marks a protocol reply line on the helper's `stdout`.
pub const REPLY_PREFIX: &str = "llm-local-reply ";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Request {
    Hello(HelloRequest),
    CheckAvailability(CheckAvailabilityRequest),
    Complete(CompleteRequest),
}

impl Request {
    pub fn hello() -> Self {
        Self::Hello(HelloRequest {
            protocol_version: PROTOCOL_VERSION,
        })
    }

    pub fn check_availability() -> Self {
        Self::CheckAvailability(CheckAvailabilityRequest {})
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HelloRequest {
    pub protocol_version: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CheckAvailabilityRequest {}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CompleteRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    pub messages: Vec<WireMessage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream: Option<bool>,
}

impl CompleteRequest {
    pub fn try_from_llm_request(request: &LlmRequest) -> AppResult<Self> {
        if let Some(temperature) = request.temperature
            && !temperature.is_finite()
        {
            return Err(AppError::validation(
                "LLM temperature must be a finite number",
            ));
        }
        Ok(Self {
            model_id: request.model_id.as_ref().map(|id| id.as_str().to_owned()),
            messages: request.messages.iter().map(WireMessage::from).collect(),
            temperature: request.temperature,
            max_tokens: request.max_tokens,
            stream: request.stream,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WireMessage {
    pub role: WireRole,
    pub content: String,
}

impl From<&LlmMessage> for WireMessage {
    fn from(message: &LlmMessage) -> Self {
        Self {
            role: WireRole::from(message.role),
            content: message.content.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WireRole {
    System,
    User,
    Assistant,
}

impl From<LlmRole> for WireRole {
    fn from(role: LlmRole) -> Self {
        match role {
            LlmRole::System => Self::System,
            LlmRole::User => Self::User,
            LlmRole::Assistant => Self::Assistant,
        }
    }
}

impl From<WireRole> for LlmRole {
    fn from(role: WireRole) -> Self {
        match role {
            WireRole::System => Self::System,
            WireRole::User => Self::User,
            WireRole::Assistant => Self::Assistant,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Reply {
    Hello(HelloReply),
    Availability(AvailabilityReply),
    Chunk(ChunkReply),
    Done(DoneReply),
    Error(WireError),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HelloReply {
    pub protocol_version: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum UnavailableReason {
    /// Host operating system version is below what the helper requires.
    UnsupportedOsVersion,
    /// Required system capability or setting is disabled.
    FeatureDisabled,
    /// Machine hardware cannot run the local model.
    UnsupportedHardware,
    /// Model assets are not downloaded, prepared, or ready yet.
    ModelNotReady,
    /// Unavailability reason not covered by the variants above.
    Other,
}

/// Validated availability status returned by a helper subprocess.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Availability {
    Available,
    Unavailable {
        reason: UnavailableReason,
        /// English diagnostic detail for logs; not for direct display to end users.
        detail: Option<String>,
    },
}

impl Availability {
    pub fn is_available(&self) -> bool {
        matches!(self, Self::Available)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AvailabilityReply {
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<UnavailableReason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl AvailabilityReply {
    pub fn available() -> Self {
        Self {
            available: true,
            reason: None,
            detail: None,
        }
    }

    pub fn unavailable(reason: UnavailableReason, detail: Option<String>) -> Self {
        Self {
            available: false,
            reason: Some(reason),
            detail,
        }
    }

    pub fn into_availability(self) -> AppResult<Availability> {
        if self.available {
            if self.reason.is_some() {
                return Err(AppError::llm(
                    "invalid availability reply: 'reason' must not be set when available is true",
                ));
            }
            Ok(Availability::Available)
        } else {
            let Some(reason) = self.reason else {
                return Err(AppError::llm(
                    "invalid availability reply: 'reason' is required when available is false",
                ));
            };
            Ok(Availability::Unavailable {
                reason,
                detail: self.detail,
            })
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChunkReply {
    pub delta: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DoneReply {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<WireTokenUsage>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub truncated: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WireTokenUsage {
    pub prompt_tokens: u32,
    pub completion_tokens: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_tokens: Option<u32>,
}

impl From<TokenUsage> for WireTokenUsage {
    fn from(usage: TokenUsage) -> Self {
        Self {
            prompt_tokens: usage.prompt_tokens,
            completion_tokens: usage.completion_tokens,
            total_tokens: Some(usage.total_tokens),
        }
    }
}

impl From<WireTokenUsage> for TokenUsage {
    fn from(usage: WireTokenUsage) -> Self {
        match usage.total_tokens {
            Some(total_tokens) => Self {
                prompt_tokens: usage.prompt_tokens,
                completion_tokens: usage.completion_tokens,
                total_tokens,
            },
            None => Self::new(usage.prompt_tokens, usage.completion_tokens),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WireError {
    pub kind: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retryable: Option<bool>,
}

const ERROR_KINDS: &[(&str, ErrorKind)] = &[
    ("validation", ErrorKind::Validation),
    ("notFound", ErrorKind::NotFound),
    ("alreadyExists", ErrorKind::AlreadyExists),
    ("permissionDenied", ErrorKind::PermissionDenied(None)),
    ("audioDevice", ErrorKind::AudioDevice),
    ("asrEngine", ErrorKind::AsrEngine),
    ("llmEngine", ErrorKind::LlmEngine),
    ("textInjection", ErrorKind::TextInjection),
    ("hotkey", ErrorKind::Hotkey),
    ("storage", ErrorKind::Storage),
    ("secretStore", ErrorKind::SecretStore),
    ("secretMissing", ErrorKind::SecretMissing),
    ("authenticationFailed", ErrorKind::AuthenticationFailed),
    ("modelStore", ErrorKind::ModelStore),
    (
        "systemTranslationUnsupportedOsVersion",
        ErrorKind::SystemTranslationUnsupportedOsVersion,
    ),
    (
        "systemTranslationLanguagePackMissing",
        ErrorKind::SystemTranslationLanguagePackMissing,
    ),
    (
        "systemTranslationUnsupportedLanguage",
        ErrorKind::SystemTranslationUnsupportedLanguage,
    ),
    ("checksumMismatch", ErrorKind::ChecksumMismatch),
    ("network", ErrorKind::Network),
    ("rateLimited", ErrorKind::RateLimited),
    ("timeout", ErrorKind::Timeout),
    ("cancelled", ErrorKind::Cancelled),
    ("unsupported", ErrorKind::Unsupported),
    ("internal", ErrorKind::Internal),
];

impl From<&AppError> for WireError {
    fn from(error: &AppError) -> Self {
        let normalized = match &error.kind {
            ErrorKind::PermissionDenied(_) => ErrorKind::PermissionDenied(None),
            other => other.clone(),
        };
        let kind = ERROR_KINDS
            .iter()
            .find(|(_, known)| *known == normalized)
            .map_or_else(
                || match &normalized {
                    ErrorKind::Custom(name) => name.clone(),
                    other => other.to_string(),
                },
                |(name, _)| (*name).to_owned(),
            );
        Self {
            kind,
            message: error.message.clone(),
            retryable: Some(error.retryable),
        }
    }
}

impl WireError {
    pub fn into_app_error(self) -> AppResult<AppError> {
        if self.kind.trim().is_empty() {
            return Err(AppError::llm(
                "invalid error reply: 'kind' must not be empty",
            ));
        }
        let kind = ERROR_KINDS
            .iter()
            .find(|(name, _)| *name == self.kind)
            .map_or_else(
                || ErrorKind::Custom(self.kind.clone()),
                |(_, known)| known.clone(),
            );
        let mut error = AppError::new(kind, self.message);
        if let Some(retryable) = self.retryable {
            error = error.with_retryable(retryable);
        }
        Ok(error)
    }
}

pub fn encode_request(request: &Request) -> AppResult<String> {
    serde_json::to_string(request)
        .map_err(|err| AppError::internal(format!("could not serialize local LLM request: {err}")))
}

pub fn encode_reply(reply: &Reply) -> AppResult<String> {
    serde_json::to_string(reply)
        .map_err(|err| AppError::internal(format!("could not serialize local LLM reply: {err}")))
}

pub fn write_request(out: &mut impl Write, request: &Request) -> io::Result<()> {
    let text = serde_json::to_string(request).map_err(io::Error::other)?;
    out.write_all(text.as_bytes())?;
    out.write_all(b"\n")?;
    out.flush()
}

pub fn write_reply(out: &mut impl Write, reply: &Reply) -> io::Result<()> {
    let text = serde_json::to_string(reply).map_err(io::Error::other)?;
    out.write_all(REPLY_PREFIX.as_bytes())?;
    out.write_all(text.as_bytes())?;
    out.write_all(b"\n")?;
    out.flush()
}

/// Reads one raw line with trailing `\r` and `\n` removed, or `None` at EOF.
///
/// Kept as raw bytes so stray helper chatter in non-UTF-8 encodings does not fail before
/// [`split_reply_prefix`] separates it from the reply payload.
pub fn read_raw_line(input: &mut impl BufRead) -> io::Result<Option<Vec<u8>>> {
    let mut line = Vec::new();
    let count = input.read_until(b'\n', &mut line)?;
    if count == 0 {
        return Ok(None);
    }
    while line
        .last()
        .is_some_and(|byte| matches!(byte, b'\r' | b'\n'))
    {
        line.pop();
    }
    Ok(Some(line))
}

pub(crate) fn split_prefix<'a>(line: &'a [u8], prefix: &str) -> (&'a [u8], Option<&'a [u8]>) {
    let prefix = prefix.as_bytes();
    match line
        .windows(prefix.len())
        .position(|window| window == prefix)
    {
        Some(index) => (&line[..index], Some(&line[index + prefix.len()..])),
        None => (line, None),
    }
}

/// Splits a raw `stdout` line into `(chatter, reply_payload)` around the first [`REPLY_PREFIX`].
pub fn split_reply_prefix(line: &[u8]) -> (&[u8], Option<&[u8]>) {
    split_prefix(line, REPLY_PREFIX)
}

/// Parses a UTF-8 JSON reply payload (after [`REPLY_PREFIX`] has been stripped).
pub fn decode_reply(payload: &[u8]) -> AppResult<Reply> {
    serde_json::from_slice(payload)
        .map_err(|err| AppError::llm(format!("local LLM helper sent an invalid reply: {err}")))
}

/// Parses a handshake reply so a helper speaking a different protocol version with extra fields
/// still produces `Reply::Hello` with its `protocol_version` instead of a JSON field error.
pub fn decode_handshake_reply(payload: &[u8]) -> AppResult<Reply> {
    let value: Value = serde_json::from_slice(payload).map_err(|err| {
        AppError::llm(format!(
            "local LLM helper sent an invalid handshake reply: {err}"
        ))
    })?;
    if value.get("type").and_then(Value::as_str) == Some("hello")
        && let Some(raw_version) = value.get("protocolVersion").and_then(Value::as_u64)
        && let Ok(version) = u32::try_from(raw_version)
        && version != PROTOCOL_VERSION
    {
        return Ok(Reply::Hello(HelloReply {
            protocol_version: version,
        }));
    }
    serde_json::from_value(value).map_err(|err| {
        AppError::llm(format!(
            "local LLM helper sent an invalid handshake reply: {err}"
        ))
    })
}
