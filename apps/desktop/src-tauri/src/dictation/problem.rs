//! What the page is told when something fails: what kind of failure it is, which the page says
//! in the user's language. The system's own words, in English, only go to the log.

use std::fmt::Display;

use dictation_types::{AppError, ErrorKind};
use runtime::LlmUnavailableKind;
use serde::Serialize;

use super::system_audio::SystemAudioUnavailableKind;
use super::views::permission_name;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Problem {
    reason: &'static str,
    /// The permission that is missing, when that is the failure.
    permission: Option<&'static str>,
}

impl Problem {
    pub(crate) fn reason(&self) -> &'static str {
        self.reason
    }

    pub(crate) fn permission(&self) -> Option<&'static str> {
        self.permission
    }
}

/// Maps an [`ErrorKind`] to its localized dictionary key, collapsing custom errors to `"other"`.
fn reason(kind: &ErrorKind) -> &'static str {
    match kind {
        ErrorKind::Validation => "validation",
        ErrorKind::NotFound => "notFound",
        ErrorKind::AlreadyExists => "alreadyExists",
        ErrorKind::PermissionDenied(_) => "permissionDenied",
        ErrorKind::AudioDevice => "audioDevice",
        ErrorKind::AsrEngine => "asrEngine",
        ErrorKind::LlmEngine => "llmEngine",
        ErrorKind::TextInjection => "textInjection",
        ErrorKind::Hotkey => "hotkey",
        ErrorKind::Storage => "storage",
        ErrorKind::SecretStore => "secretStore",
        ErrorKind::SecretMissing => "secretMissing",
        ErrorKind::AuthenticationFailed => "authenticationFailed",
        ErrorKind::ModelStore => "modelStore",
        ErrorKind::SystemSpeechAssetMissing => "systemSpeechAssetMissing",
        ErrorKind::SystemSpeechQuotaFull => "systemSpeechQuotaFull",
        ErrorKind::SystemSpeechUnsupportedOsVersion => "systemSpeechUnsupportedOsVersion",
        ErrorKind::SystemTranslationUnsupportedOsVersion => "systemTranslationUnsupportedOsVersion",
        ErrorKind::SystemTranslationLanguagePackMissing => "systemTranslationLanguagePackMissing",
        ErrorKind::SystemTranslationUnsupportedLanguage => "systemTranslationUnsupportedLanguage",
        ErrorKind::ChecksumMismatch => "checksumMismatch",
        ErrorKind::Network => "network",
        ErrorKind::RateLimited => "rateLimited",
        ErrorKind::Timeout => "timeout",
        ErrorKind::Cancelled => "cancelled",
        ErrorKind::Unsupported => "unsupported",
        ErrorKind::UnsupportedLanguage => "unsupportedLanguage",
        ErrorKind::UnsupportedLanguageCombination => "unsupportedLanguageCombination",
        ErrorKind::UnsupportedLanguageVariants => "unsupportedLanguageVariants",
        ErrorKind::Internal => "internal",
        ErrorKind::Custom(_) => "other",
    }
}

impl From<&AppError> for Problem {
    fn from(error: &AppError) -> Self {
        Self {
            reason: reason(&error.kind),
            permission: match error.kind {
                ErrorKind::PermissionDenied(Some(kind)) => Some(permission_name(kind)),
                _ => None,
            },
        }
    }
}

pub(crate) fn problem(error: AppError) -> Problem {
    Problem::from(&error)
}

/// A failure outside dictation's own, such as a task that could not finish.
pub(crate) fn internal(error: impl Display) -> Problem {
    problem(AppError::internal(error.to_string()))
}

/// The settings file could not be read or written.
pub(crate) fn storage(error: impl Display) -> Problem {
    problem(AppError::storage(error.to_string()))
}

pub(crate) fn llm_unavailable_reason(kind: LlmUnavailableKind) -> &'static str {
    match kind {
        LlmUnavailableKind::HelperMissing => "helperMissing",
        LlmUnavailableKind::UnsupportedOsVersion => "unsupportedOsVersion",
        LlmUnavailableKind::SystemTranslationUnsupportedOsVersion => {
            "systemTranslationUnsupportedOsVersion"
        }
        LlmUnavailableKind::FeatureDisabled => "featureDisabled",
        LlmUnavailableKind::UnsupportedHardware => "unsupportedHardware",
        LlmUnavailableKind::ModelNotReady => "modelNotReady",
        LlmUnavailableKind::SecretMissing => "secretMissing",
        LlmUnavailableKind::Other => "other",
    }
}

pub(crate) fn system_audio_unavailable_reason(kind: SystemAudioUnavailableKind) -> &'static str {
    match kind {
        SystemAudioUnavailableKind::UnsupportedOsVersion => "unsupportedOsVersion",
        SystemAudioUnavailableKind::UnsupportedPlatform => "unsupportedPlatform",
        SystemAudioUnavailableKind::Other => "other",
    }
}

#[cfg(test)]
mod tests {
    use dictation_types::PermissionKind;

    use super::*;

    const LOCALES: &[&str] = &[
        include_str!("../../../src/i18n/locales/en.json"),
        include_str!("../../../src/i18n/locales/zh-CN.json"),
        include_str!("../../../src/i18n/locales/zh-TW.json"),
    ];

    fn every_kind() -> Vec<ErrorKind> {
        let kinds = vec![
            ErrorKind::Validation,
            ErrorKind::NotFound,
            ErrorKind::AlreadyExists,
            ErrorKind::PermissionDenied(None),
            ErrorKind::AudioDevice,
            ErrorKind::AsrEngine,
            ErrorKind::LlmEngine,
            ErrorKind::TextInjection,
            ErrorKind::Hotkey,
            ErrorKind::Storage,
            ErrorKind::SecretStore,
            ErrorKind::SecretMissing,
            ErrorKind::AuthenticationFailed,
            ErrorKind::ModelStore,
            ErrorKind::SystemSpeechAssetMissing,
            ErrorKind::SystemSpeechQuotaFull,
            ErrorKind::SystemSpeechUnsupportedOsVersion,
            ErrorKind::SystemTranslationUnsupportedOsVersion,
            ErrorKind::SystemTranslationLanguagePackMissing,
            ErrorKind::SystemTranslationUnsupportedLanguage,
            ErrorKind::ChecksumMismatch,
            ErrorKind::Network,
            ErrorKind::RateLimited,
            ErrorKind::Timeout,
            ErrorKind::Cancelled,
            ErrorKind::Unsupported,
            ErrorKind::UnsupportedLanguage,
            ErrorKind::UnsupportedLanguageCombination,
            ErrorKind::UnsupportedLanguageVariants,
            ErrorKind::Internal,
            ErrorKind::Custom(String::new()),
        ];
        for kind in &kinds {
            match kind {
                ErrorKind::Validation
                | ErrorKind::NotFound
                | ErrorKind::AlreadyExists
                | ErrorKind::PermissionDenied(_)
                | ErrorKind::AudioDevice
                | ErrorKind::AsrEngine
                | ErrorKind::LlmEngine
                | ErrorKind::TextInjection
                | ErrorKind::Hotkey
                | ErrorKind::Storage
                | ErrorKind::SecretStore
                | ErrorKind::SecretMissing
                | ErrorKind::AuthenticationFailed
                | ErrorKind::ModelStore
                | ErrorKind::SystemSpeechAssetMissing
                | ErrorKind::SystemSpeechQuotaFull
                | ErrorKind::SystemSpeechUnsupportedOsVersion
                | ErrorKind::SystemTranslationUnsupportedOsVersion
                | ErrorKind::SystemTranslationLanguagePackMissing
                | ErrorKind::SystemTranslationUnsupportedLanguage
                | ErrorKind::ChecksumMismatch
                | ErrorKind::Network
                | ErrorKind::RateLimited
                | ErrorKind::Timeout
                | ErrorKind::Cancelled
                | ErrorKind::Unsupported
                | ErrorKind::UnsupportedLanguage
                | ErrorKind::UnsupportedLanguageCombination
                | ErrorKind::UnsupportedLanguageVariants
                | ErrorKind::Internal
                | ErrorKind::Custom(_) => {}
            }
        }
        kinds
    }

    fn every_llm_unavailable_kind() -> Vec<LlmUnavailableKind> {
        let kinds = vec![
            LlmUnavailableKind::HelperMissing,
            LlmUnavailableKind::UnsupportedOsVersion,
            LlmUnavailableKind::SystemTranslationUnsupportedOsVersion,
            LlmUnavailableKind::FeatureDisabled,
            LlmUnavailableKind::UnsupportedHardware,
            LlmUnavailableKind::ModelNotReady,
            LlmUnavailableKind::SecretMissing,
            LlmUnavailableKind::Other,
        ];
        for kind in &kinds {
            match kind {
                LlmUnavailableKind::HelperMissing
                | LlmUnavailableKind::UnsupportedOsVersion
                | LlmUnavailableKind::SystemTranslationUnsupportedOsVersion
                | LlmUnavailableKind::FeatureDisabled
                | LlmUnavailableKind::UnsupportedHardware
                | LlmUnavailableKind::ModelNotReady
                | LlmUnavailableKind::SecretMissing
                | LlmUnavailableKind::Other => {}
            }
        }
        kinds
    }

    fn every_system_audio_unavailable_kind() -> Vec<SystemAudioUnavailableKind> {
        let kinds = vec![
            SystemAudioUnavailableKind::UnsupportedOsVersion,
            SystemAudioUnavailableKind::UnsupportedPlatform,
            SystemAudioUnavailableKind::Other,
        ];
        for kind in &kinds {
            match kind {
                SystemAudioUnavailableKind::UnsupportedOsVersion
                | SystemAudioUnavailableKind::UnsupportedPlatform
                | SystemAudioUnavailableKind::Other => {}
            }
        }
        kinds
    }

    fn every_permission_kind() -> Vec<PermissionKind> {
        let kinds = vec![
            PermissionKind::Microphone,
            PermissionKind::Accessibility,
            PermissionKind::InputMonitoring,
            PermissionKind::SystemAudio,
            PermissionKind::PortalGlobalShortcuts,
            PermissionKind::PortalRemoteInput,
        ];
        for kind in &kinds {
            match kind {
                PermissionKind::Microphone
                | PermissionKind::Accessibility
                | PermissionKind::InputMonitoring
                | PermissionKind::SystemAudio
                | PermissionKind::PortalGlobalShortcuts
                | PermissionKind::PortalRemoteInput => {}
            }
        }
        kinds
    }

    #[test]
    fn every_reason_and_permission_has_words_in_every_language() {
        let permissions = every_permission_kind();
        for locale in LOCALES {
            let words: serde_json::Value =
                serde_json::from_str(locale).expect("a locale file is not valid JSON");
            let errors = &words["errors"];
            let capsule_errors = &words["dictation"]["capsule"]["errors"];
            for kind in every_kind() {
                let reason = reason(&kind);
                assert!(
                    errors[reason]
                        .as_str()
                        .is_some_and(|text| !text.trim().is_empty()),
                    "no words for the reason {reason}"
                );
                assert!(
                    capsule_errors[reason]
                        .as_str()
                        .is_some_and(|text| !text.trim().is_empty()),
                    "no capsule words for the reason {reason}"
                );
            }
            for &kind in &permissions {
                let name = permission_name(kind);
                assert!(
                    errors["permissions"][name]
                        .as_str()
                        .is_some_and(|text| !text.trim().is_empty()),
                    "no error words for the {name} permission"
                );
                assert!(
                    capsule_errors["permissions"][name]
                        .as_str()
                        .is_some_and(|text| !text.trim().is_empty()),
                    "no capsule error words for the {name} permission"
                );
                assert!(
                    words["onboarding"]["permissions"][name]["title"]
                        .as_str()
                        .is_some_and(|text| !text.trim().is_empty()),
                    "no title for the {name} permission"
                );
                assert!(
                    words["onboarding"]["permissions"][name]["description"]
                        .as_str()
                        .is_some_and(|text| !text.trim().is_empty()),
                    "no description for the {name} permission"
                );
            }
            for kind in every_llm_unavailable_kind() {
                let reason = llm_unavailable_reason(kind);
                assert!(
                    errors["llmUnavailable"][reason]
                        .as_str()
                        .is_some_and(|text| !text.trim().is_empty()),
                    "no words for the llmUnavailable reason {reason}"
                );
            }
            for kind in every_system_audio_unavailable_kind() {
                let reason = system_audio_unavailable_reason(kind);
                assert!(
                    errors["systemAudioUnavailable"][reason]
                        .as_str()
                        .is_some_and(|text| !text.trim().is_empty()),
                    "no words for the systemAudioUnavailable reason {reason}"
                );
            }
        }
    }

    #[test]
    fn capability_and_system_asset_errors_map_to_distinct_problem_reasons() {
        let cases = [
            (
                AppError::unsupported_language("model does not support fi"),
                "unsupportedLanguage",
            ),
            (
                AppError::unsupported_language_combination("model allows one language"),
                "unsupportedLanguageCombination",
            ),
            (
                AppError::unsupported_language_variants("model allows one locale variant"),
                "unsupportedLanguageVariants",
            ),
            (
                AppError::system_speech_asset_missing("system asset not installed"),
                "systemSpeechAssetMissing",
            ),
            (
                AppError::system_speech_quota_full("too many reserved locales"),
                "systemSpeechQuotaFull",
            ),
            (
                AppError::system_speech_unsupported_os_version("requires newer macOS"),
                "systemSpeechUnsupportedOsVersion",
            ),
            (
                AppError::system_translation_unsupported_os_version("requires macOS 26"),
                "systemTranslationUnsupportedOsVersion",
            ),
            (
                AppError::system_translation_language_pack_missing("pack not installed"),
                "systemTranslationLanguagePackMissing",
            ),
            (
                AppError::system_translation_unsupported_language("unsupported pair"),
                "systemTranslationUnsupportedLanguage",
            ),
            (
                AppError::secret_missing("missing cloud API credential"),
                "secretMissing",
            ),
            (
                AppError::authentication_failed("rejected cloud API credential"),
                "authenticationFailed",
            ),
            (AppError::model("corrupted weights"), "modelStore"),
            (AppError::unsupported("unsupported hardware"), "unsupported"),
        ];
        for (error, expected_reason) in cases {
            let view = Problem::from(&error);
            assert_eq!(view.reason, expected_reason, "{error}");
            assert_eq!(view.permission, None);
        }
        assert_eq!(
            llm_unavailable_reason(LlmUnavailableKind::UnsupportedOsVersion),
            "unsupportedOsVersion"
        );
        assert_eq!(
            llm_unavailable_reason(LlmUnavailableKind::SystemTranslationUnsupportedOsVersion),
            "systemTranslationUnsupportedOsVersion"
        );
    }

    #[test]
    fn portal_permission_denials_serialize_with_camel_case_names() {
        for (kind, expected_name) in [
            (
                PermissionKind::PortalGlobalShortcuts,
                "portalGlobalShortcuts",
            ),
            (PermissionKind::PortalRemoteInput, "portalRemoteInput"),
        ] {
            let view = Problem::from(&AppError::permission_denied(Some(kind), "portal denied"));
            assert_eq!(
                serde_json::to_value(&view).expect("valid JSON"),
                serde_json::json!({
                    "reason": "permissionDenied",
                    "permission": expected_name,
                })
            );
        }
    }
}
