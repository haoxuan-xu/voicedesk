use dictation_types::{AppError, ErrorKind};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WireError {
    pub kind: String,
    pub message: String,
    pub retryable: bool,
}

/// A kind without a name here crosses as its own text.
const KINDS: &[(&str, ErrorKind)] = &[
    ("validation", ErrorKind::Validation),
    ("not-found", ErrorKind::NotFound),
    ("already-exists", ErrorKind::AlreadyExists),
    ("permission-denied", ErrorKind::PermissionDenied(None)),
    ("audio-device", ErrorKind::AudioDevice),
    ("asr-engine", ErrorKind::AsrEngine),
    ("llm-engine", ErrorKind::LlmEngine),
    ("text-injection", ErrorKind::TextInjection),
    ("hotkey", ErrorKind::Hotkey),
    ("storage", ErrorKind::Storage),
    ("secret-store", ErrorKind::SecretStore),
    ("secret-missing", ErrorKind::SecretMissing),
    ("authentication-failed", ErrorKind::AuthenticationFailed),
    ("model-store", ErrorKind::ModelStore),
    (
        "system-speech-asset-missing",
        ErrorKind::SystemSpeechAssetMissing,
    ),
    ("system-speech-quota-full", ErrorKind::SystemSpeechQuotaFull),
    (
        "system-speech-unsupported-os-version",
        ErrorKind::SystemSpeechUnsupportedOsVersion,
    ),
    ("checksum-mismatch", ErrorKind::ChecksumMismatch),
    ("network", ErrorKind::Network),
    ("rate-limited", ErrorKind::RateLimited),
    ("timeout", ErrorKind::Timeout),
    ("cancelled", ErrorKind::Cancelled),
    ("unsupported", ErrorKind::Unsupported),
    ("unsupported-language", ErrorKind::UnsupportedLanguage),
    (
        "unsupported-language-combination",
        ErrorKind::UnsupportedLanguageCombination,
    ),
    (
        "unsupported-language-variants",
        ErrorKind::UnsupportedLanguageVariants,
    ),
    ("internal", ErrorKind::Internal),
];

impl From<&AppError> for WireError {
    fn from(err: &AppError) -> Self {
        let kind = match &err.kind {
            ErrorKind::PermissionDenied(_) => ErrorKind::PermissionDenied(None),
            other => other.clone(),
        };
        let name = KINDS
            .iter()
            .find(|(_, known)| *known == kind)
            .map_or_else(|| kind.to_string(), |(name, _)| (*name).to_owned());
        Self {
            kind: name,
            message: err.message.clone(),
            retryable: err.retryable,
        }
    }
}

impl From<WireError> for AppError {
    fn from(err: WireError) -> Self {
        let kind = KINDS
            .iter()
            .find(|(name, _)| *name == err.kind)
            .map_or_else(
                || ErrorKind::Custom(err.kind.clone()),
                |(_, kind)| kind.clone(),
            );
        AppError::new(kind, err.message).with_retryable(err.retryable)
    }
}
