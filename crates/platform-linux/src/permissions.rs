//! Linux permission reporting and request handling.
//!
//! Unsandboxed Linux desktop sessions do not expose a system-wide microphone permission gate or a
//! portable settings URI, X11 does not require OS authorization for global shortcuts or synthetic
//! input, and Wayland desktop portals (`GlobalShortcuts`, `RemoteDesktop`) cannot be queried
//! ahead of time without prompting. Rather than fabricating granted or denied states,
//! [`LinuxPermissions::permissions`] returns an empty [`PermissionReport`] (`status_of` reports
//! `NotDetermined` and `all_granted` stays `true`), while runtime portal denials are surfaced
//! directly when portal sessions are created.

use dictation_api::PermissionProvider;
use dictation_types::{AppError, AppResult, PermissionKind, PermissionReport};

use crate::session::{DisplayServer, current_display_server};

fn not_needed(kind: PermissionKind) -> AppError {
    AppError::validation(format!(
        "dictation on Linux does not need the {kind} permission"
    ))
}

fn not_needed_on_x11(kind: PermissionKind) -> AppError {
    AppError::validation(format!(
        "dictation in a Linux X11 session does not need the {kind} permission"
    ))
}

/// [`PermissionProvider`] for Linux desktop sessions.
///
/// By default the active display server is resolved through [`current_display_server`]; tests may
/// pin a specific [`DisplayServer`] with [`Self::for_display_server`].
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct LinuxPermissions {
    display_server: Option<DisplayServer>,
}

impl LinuxPermissions {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn for_display_server(display_server: DisplayServer) -> Self {
        Self {
            display_server: Some(display_server),
        }
    }

    fn display_server(&self) -> DisplayServer {
        self.display_server.unwrap_or_else(current_display_server)
    }
}

impl PermissionProvider for LinuxPermissions {
    fn permissions(&self) -> AppResult<PermissionReport> {
        Ok(PermissionReport::default())
    }

    fn request(&self, kind: PermissionKind) -> AppResult<()> {
        match kind {
            PermissionKind::Microphone => Err(AppError::unsupported(
                "Linux desktop sessions do not provide a system microphone permission prompt",
            )),
            PermissionKind::PortalGlobalShortcuts | PermissionKind::PortalRemoteInput => {
                match self.display_server() {
                    DisplayServer::X11 => Err(not_needed_on_x11(kind)),
                    DisplayServer::Wayland => Err(AppError::unsupported(format!(
                        "{kind} is requested by the desktop portal when first used"
                    ))),
                    DisplayServer::Unknown => Err(AppError::unsupported(format!(
                        "{kind} requires an active Wayland session and cannot be pre-requested"
                    ))),
                }
            }
            PermissionKind::Accessibility
            | PermissionKind::InputMonitoring
            | PermissionKind::SystemAudio => Err(not_needed(kind)),
        }
    }

    fn open_settings(&self, kind: PermissionKind) -> AppResult<()> {
        match kind {
            PermissionKind::Microphone => Err(AppError::unsupported(
                "Linux has no portable system settings page for microphone permissions",
            )),
            PermissionKind::PortalGlobalShortcuts | PermissionKind::PortalRemoteInput => {
                match self.display_server() {
                    DisplayServer::X11 => Err(not_needed_on_x11(kind)),
                    DisplayServer::Wayland | DisplayServer::Unknown => Err(AppError::unsupported(
                        format!("Linux has no portable system settings page for {kind}"),
                    )),
                }
            }
            PermissionKind::Accessibility
            | PermissionKind::InputMonitoring
            | PermissionKind::SystemAudio => Err(not_needed(kind)),
        }
    }
}
