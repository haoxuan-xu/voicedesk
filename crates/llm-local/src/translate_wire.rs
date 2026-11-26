//! Line-delimited JSON wire protocol between the host application and the system translation
//! helper subprocess.
//!
//! # Framing
//!
//! - **Host to helper (`stdin`)**: one UTF-8 JSON object per line, terminated by `\n`, no prefix.
//! - **Helper to host (`stdout`)**: one UTF-8 JSON object per line, prefixed with
//!   [`REPLY_PREFIX`] (`"system-translate-reply "`), terminated by `\n`.
//! - Any bytes before [`REPLY_PREFIX`] (or lines without it) are treated as stray chatter and
//!   forwarded to the host's `stderr`.
//!
//! # Operations
//!
//! 1. `hello`: version handshake using [`PROTOCOL_VERSION`].
//! 2. `checkAvailability`: checks OS support and returns supported BCP 47 language identifiers.
//! 3. `checkLanguagePairs`: read-only check of offline pack availability for each source language
//!    against a target language; never triggers downloads.
//! 4. `translate`: offline translation of plain text into `targetLanguage`.

use std::io::{self, Write};

use dictation_types::{AppError, AppResult, Language, TranslationRequest};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use crate::wire::{WireError, read_raw_line};

/// Current wire protocol version spoken by the system translation helper.
pub const PROTOCOL_VERSION: u32 = 1;

/// Exact ASCII prefix marking a protocol reply line on the helper's `stdout`.
pub const REPLY_PREFIX: &str = "system-translate-reply ";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Request {
    Hello(HelloRequest),
    CheckAvailability(CheckAvailabilityRequest),
    CheckLanguagePairs(CheckLanguagePairsRequest),
    Translate(TranslateRequest),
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CheckLanguagePairsRequest {
    pub source_languages: Vec<String>,
    pub target_language: String,
}

impl CheckLanguagePairsRequest {
    pub fn try_from_languages(
        source_languages: &[Language],
        target_language: &Language,
    ) -> AppResult<Self> {
        if source_languages.is_empty() {
            return Err(AppError::validation(
                "at least one source language is required to check translation pairs",
            ));
        }
        Ok(Self {
            source_languages: source_languages.iter().map(Language::code).collect(),
            target_language: target_language.code(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TranslateRequest {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_language_candidates: Option<Vec<String>>,
    pub target_language: String,
}

impl TranslateRequest {
    pub fn try_from_translation_request(request: &TranslationRequest) -> AppResult<Self> {
        if request.text.trim().is_empty() {
            return Err(AppError::validation(
                "translation input text must not be empty",
            ));
        }
        let source_language = request.source_language.as_ref().map(Language::code);
        let source_language_candidates =
            (!request.source_language_candidates.is_empty()).then(|| {
                request
                    .source_language_candidates
                    .iter()
                    .map(Language::code)
                    .collect()
            });
        Ok(Self {
            text: request.text.clone(),
            source_language,
            source_language_candidates,
            target_language: request.target_language.code(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Reply {
    Hello(HelloReply),
    Availability(AvailabilityReply),
    LanguagePairs(LanguagePairsReply),
    Translated(TranslatedReply),
    Error(WireError),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HelloReply {
    pub protocol_version: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TranslationUnavailableReason {
    UnsupportedOsVersion,
    Other,
}

impl From<TranslationUnavailableReason> for crate::wire::UnavailableReason {
    fn from(reason: TranslationUnavailableReason) -> Self {
        match reason {
            TranslationUnavailableReason::UnsupportedOsVersion => Self::UnsupportedOsVersion,
            TranslationUnavailableReason::Other => Self::Other,
        }
    }
}

/// Validated availability status returned by the system translation helper.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TranslationAvailability {
    Available {
        supported_languages: Vec<String>,
    },
    Unavailable {
        reason: TranslationUnavailableReason,
        /// English diagnostic detail for logs only.
        detail: Option<String>,
    },
}

impl TranslationAvailability {
    pub fn is_available(&self) -> bool {
        matches!(self, Self::Available { .. })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AvailabilityReply {
    pub available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supported_languages: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<TranslationUnavailableReason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl AvailabilityReply {
    pub fn available(supported_languages: Vec<String>) -> Self {
        Self {
            available: true,
            supported_languages: Some(supported_languages),
            reason: None,
            detail: None,
        }
    }

    pub fn unavailable(reason: TranslationUnavailableReason, detail: Option<String>) -> Self {
        Self {
            available: false,
            supported_languages: None,
            reason: Some(reason),
            detail,
        }
    }

    pub fn into_availability(self) -> AppResult<TranslationAvailability> {
        if self.available {
            if self.reason.is_some() {
                return Err(AppError::llm(
                    "invalid translation availability reply: 'reason' must not be set when available is true",
                ));
            }
            Ok(TranslationAvailability::Available {
                supported_languages: self.supported_languages.unwrap_or_default(),
            })
        } else {
            let Some(reason) = self.reason else {
                return Err(AppError::llm(
                    "invalid translation availability reply: 'reason' is required when available is false",
                ));
            };
            Ok(TranslationAvailability::Unavailable {
                reason,
                detail: self.detail,
            })
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LanguagePairStatus {
    Installed,
    NotInstalled,
    SameLanguage,
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LanguagePairStatusItem {
    pub source_language: String,
    pub target_language: String,
    pub status: LanguagePairStatus,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LanguagePairsReply {
    pub items: Vec<LanguagePairStatusItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TranslatedReply {
    pub text: String,
    pub source_language: String,
    pub target_language: String,
}

pub fn encode_request(request: &Request) -> AppResult<String> {
    serde_json::to_string(request).map_err(|err| {
        AppError::internal(format!(
            "could not serialize system translation request: {err}"
        ))
    })
}

pub fn encode_reply(reply: &Reply) -> AppResult<String> {
    serde_json::to_string(reply).map_err(|err| {
        AppError::internal(format!(
            "could not serialize system translation reply: {err}"
        ))
    })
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

/// Splits a raw `stdout` line into `(chatter, reply_payload)` around the first [`REPLY_PREFIX`].
pub fn split_reply_prefix(line: &[u8]) -> (&[u8], Option<&[u8]>) {
    crate::wire::split_prefix(line, REPLY_PREFIX)
}

/// Parses a UTF-8 JSON reply payload (after [`REPLY_PREFIX`] has been stripped).
pub fn decode_reply(payload: &[u8]) -> AppResult<Reply> {
    serde_json::from_slice(payload).map_err(|err| {
        AppError::llm(format!(
            "system translation helper sent an invalid reply: {err}"
        ))
    })
}

/// Parses a handshake reply so a helper speaking a different protocol version with extra fields
/// still produces `Reply::Hello` with its `protocol_version` instead of a JSON field error.
pub fn decode_handshake_reply(payload: &[u8]) -> AppResult<Reply> {
    let value: Value = serde_json::from_slice(payload).map_err(|err| {
        AppError::llm(format!(
            "system translation helper sent an invalid handshake reply: {err}"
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
            "system translation helper sent an invalid handshake reply: {err}"
        ))
    })
}
