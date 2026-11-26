//! Windows platform services. Matching rules, hook health tracking, clipboard restoration rules,
//! grapheme-cluster diffing, synthetic input planning, insertion orchestration, permission
//! mapping, credential target-name and size validation, and configuration loading are plain Rust
//! code that builds and tests on every operating system.

pub mod clipboard;
pub mod clipboard_contents;
pub mod clipboard_formats_data;
mod clock;
mod config;
pub mod credentials;
mod delivery;
mod hook_health;
mod hook_stop;
mod hotkeys;
mod input;
pub mod insertion;
mod insertion_parts;
mod insertion_wait;
mod key_capture;
pub mod keyboard_input;
pub mod keys;
mod keys_data;
mod keys_down;
pub mod permissions;
mod shortcut_matcher;
mod trigger;
pub mod typing_edit;

#[cfg(target_os = "windows")]
mod clipboard_owner;
#[cfg(target_os = "windows")]
mod clipboard_win32;
#[cfg(target_os = "windows")]
mod credentials_win32;
#[cfg(target_os = "windows")]
pub mod elevation;
#[cfg(target_os = "windows")]
mod hook;
#[cfg(target_os = "windows")]
mod hook_system;
#[cfg(target_os = "windows")]
mod key_state;
#[cfg(target_os = "windows")]
pub mod keyboard;
#[cfg(target_os = "windows")]
mod permissions_win32;

pub use clipboard_contents::{
    ClipboardContents, ClipboardEntry, ClipboardFormat, ClipboardSnapshot, FormatDisposition,
    ObservedFormat, classify_format, encode_utf16_nul, is_registered_format_id, should_read_format,
};
pub use clipboard_formats_data::cf;
pub use config::{BUNDLED_CONFIG, HotkeyTuning, InsertionTuning, PlatformConfig};
pub use credentials::{
    CredentialBackend, CredentialStore, ERROR_NOT_FOUND_CODE, MAX_CREDENTIAL_BLOB_BYTES,
    MAX_GENERIC_TARGET_NAME_UNITS, credential_error, format_target_name, map_delete_error,
    map_read_error, validate_secret_bytes,
};
pub use hook_health::{HealthAction, HookHealth, ProbeKind};
pub use hotkeys::WindowsHotkeySource;
pub use input::{Disposition, HookAction, InputEvent, InputKind, MouseButton};
pub use insertion::{
    Clipboard, ElevationCheck, Inserter, Keyboard, OfferNews, OwnershipToken, ProcessElevation,
    SUPPORTED_PASTE_SHORTCUTS, TextOffer, WaitStep, is_blocked_by_elevation, wait_step,
};
pub use keyboard_input::{
    ALL_MODIFIER_VKS, PlannedKey, is_extended_modifier, plan_backspace, plan_paste,
    plan_unicode_units,
};
pub use permissions::{
    MICROPHONE_SETTINGS_URI, PermissionBackend, Permissions, check_shell_execute_result,
    map_capability_access_status, settings_uri,
};
pub use shortcut_matcher::{KeyState, ShortcutMatcher};
pub use typing_edit::{TypingEdit, grapheme_utf16_chunks, typing_edit};

#[cfg(target_os = "windows")]
#[derive(Debug, Default, Clone, Copy)]
pub struct WindowsPermissions;

#[cfg(target_os = "windows")]
impl dictation_api::PermissionProvider for WindowsPermissions {
    fn permissions(&self) -> dictation_types::AppResult<dictation_types::PermissionReport> {
        Permissions::new(permissions_win32::SystemPermissionBackend).permissions()
    }

    fn request(&self, kind: dictation_types::PermissionKind) -> dictation_types::AppResult<()> {
        Permissions::new(permissions_win32::SystemPermissionBackend).request(kind)
    }

    fn open_settings(
        &self,
        kind: dictation_types::PermissionKind,
    ) -> dictation_types::AppResult<()> {
        Permissions::new(permissions_win32::SystemPermissionBackend).open_settings(kind)
    }
}

#[cfg(target_os = "windows")]
pub type WindowsSecretStore = CredentialStore<credentials_win32::SystemCredentialBackend>;

#[cfg(target_os = "windows")]
impl WindowsSecretStore {
    pub fn new(service: impl Into<String>) -> dictation_types::AppResult<Self> {
        Self::with_backend(service, credentials_win32::SystemCredentialBackend)
    }
}

#[cfg(target_os = "windows")]
pub type WindowsTextInjector =
    Inserter<clipboard::SystemClipboard, keyboard::SystemKeyboard, elevation::SystemElevationCheck>;

#[cfg(target_os = "windows")]
impl WindowsTextInjector {
    pub fn new(tuning: InsertionTuning, paste_shortcut: dictation_types::PasteShortcut) -> Self {
        let clipboard = clipboard::SystemClipboard::with_read_timeout(
            tuning.clipboard_open_attempts,
            tuning.clipboard_open_retry_interval_ms,
            tuning.clipboard_read_timeout_ms,
        );
        Self::with_parts(
            clipboard,
            keyboard::SystemKeyboard,
            elevation::SystemElevationCheck,
            tuning,
            paste_shortcut,
        )
    }
}
