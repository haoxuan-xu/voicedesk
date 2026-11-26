//! Windows permission reporting and privacy-settings launching.
//!
//! Dictation on Windows only requires microphone access. Accessibility, input monitoring, and
//! system-audio capture permissions do not exist as separate OS gates on Windows and are omitted
//! from [`PermissionReport`]. Desktop apps cannot trigger an OS consent prompt for the microphone,
//! so [`PermissionProvider::request`] returns [`dictation_types::ErrorKind::Unsupported`] for
//! [`PermissionKind::Microphone`].

use dictation_api::PermissionProvider;
use dictation_types::{AppError, AppResult, PermissionKind, PermissionReport, PermissionStatus};

/// Windows Settings URI for microphone privacy controls.
pub const MICROPHONE_SETTINGS_URI: &str = "ms-settings:privacy-microphone";

/// `AppCapabilityAccessStatus` enumerator values from WinRT.
const CAPABILITY_DENIED_BY_SYSTEM: i32 = 0;
const CAPABILITY_NOT_DECLARED_BY_APP: i32 = 1;
const CAPABILITY_DENIED_BY_USER: i32 = 2;
const CAPABILITY_USER_PROMPT_REQUIRED: i32 = 3;
const CAPABILITY_ALLOWED: i32 = 4;

/// `ShellExecuteW` returns an `INT_PTR` strictly greater than 32 on success; values up to 32 are
/// error codes.
const SHELL_EXECUTE_SUCCESS_THRESHOLD: isize = 32;

/// Maps a raw WinRT `AppCapabilityAccessStatus` value to [`PermissionStatus`]. Unknown values
/// stay [`PermissionStatus::NotDetermined`] instead of assuming access is granted.
pub fn map_capability_access_status(raw: i32) -> PermissionStatus {
    match raw {
        CAPABILITY_ALLOWED => PermissionStatus::Granted,
        CAPABILITY_DENIED_BY_USER | CAPABILITY_NOT_DECLARED_BY_APP => PermissionStatus::Denied,
        CAPABILITY_DENIED_BY_SYSTEM => PermissionStatus::Restricted,
        CAPABILITY_USER_PROMPT_REQUIRED => PermissionStatus::NotDetermined,
        _ => PermissionStatus::NotDetermined,
    }
}

/// Returns the Windows Settings URI for `kind`, or `None` when Windows has no such permission.
pub fn settings_uri(kind: PermissionKind) -> Option<&'static str> {
    match kind {
        PermissionKind::Microphone => Some(MICROPHONE_SETTINGS_URI),
        PermissionKind::Accessibility
        | PermissionKind::InputMonitoring
        | PermissionKind::SystemAudio
        | PermissionKind::PortalGlobalShortcuts
        | PermissionKind::PortalRemoteInput => None,
    }
}

/// Converts a `ShellExecuteW` return code (cast to `isize`) into an [`AppResult`].
pub fn check_shell_execute_result(code: isize) -> AppResult<()> {
    if code > SHELL_EXECUTE_SUCCESS_THRESHOLD {
        Ok(())
    } else {
        Err(AppError::internal(format!(
            "could not open Windows Settings (ShellExecuteW returned {code})"
        )))
    }
}

fn not_needed(kind: PermissionKind) -> AppError {
    AppError::validation(format!(
        "dictation on Windows does not need the {kind} permission"
    ))
}

/// Low-level OS operations behind [`Permissions`], abstracted so rules stay testable off Windows.
pub trait PermissionBackend: Send + Sync {
    fn query_microphone(&self) -> AppResult<PermissionStatus>;
    fn launch_uri(&self, uri: &str) -> AppResult<()>;
}

/// Windows [`PermissionProvider`] parameterized by its OS backend.
#[derive(Debug, Clone, Copy)]
pub struct Permissions<B> {
    backend: B,
}

impl<B> Permissions<B> {
    pub fn new(backend: B) -> Self {
        Self { backend }
    }
}

impl<B: PermissionBackend> PermissionProvider for Permissions<B> {
    fn permissions(&self) -> AppResult<PermissionReport> {
        let microphone = self.backend.query_microphone()?;
        Ok(PermissionReport::new(vec![(
            PermissionKind::Microphone,
            microphone,
        )]))
    }

    fn request(&self, kind: PermissionKind) -> AppResult<()> {
        match kind {
            PermissionKind::Microphone => Err(AppError::unsupported(
                "Windows desktop apps cannot show a system microphone permission prompt; open privacy settings instead",
            )),
            PermissionKind::Accessibility
            | PermissionKind::InputMonitoring
            | PermissionKind::SystemAudio
            | PermissionKind::PortalGlobalShortcuts
            | PermissionKind::PortalRemoteInput => Err(not_needed(kind)),
        }
    }

    fn open_settings(&self, kind: PermissionKind) -> AppResult<()> {
        let uri = settings_uri(kind).ok_or_else(|| not_needed(kind))?;
        self.backend.launch_uri(uri)
    }
}
