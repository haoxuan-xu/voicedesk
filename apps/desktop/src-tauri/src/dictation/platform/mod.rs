//! Platform-specific dictation services assembled for the host operating system.

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

use std::path::Path;
use std::sync::Arc;

use configuration::{DesktopPlatform, ProductConfig};
use dictation_api::{HotkeySource, PermissionProvider, SecretStore, TextInjector};
#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
use dictation_types::AppError;
use dictation_types::{AppResult, PasteRestoreWaits, PasteShortcut, PermissionKind};
use serde::Serialize;

/// Service identifier scoping credentials in the host OS secret store (matches `tauri.conf.json`).
#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux", test))]
pub(super) const SECRET_SERVICE: &str = "dev.haoxuan.voicedeck";

/// Test-only secret store returning `ErrorKind::Unsupported` for every operation.
#[cfg(test)]
pub(crate) struct UnsupportedSecretStore;

#[cfg(test)]
impl SecretStore for UnsupportedSecretStore {
    fn get_secret(&self, _key: &str) -> AppResult<Option<dictation_types::SecretString>> {
        Err(dictation_types::AppError::unsupported(format!(
            "credential storage is not supported on {}",
            std::env::consts::OS
        )))
    }

    fn set_secret(&self, _key: &str, _secret: dictation_types::SecretString) -> AppResult<()> {
        Err(dictation_types::AppError::unsupported(format!(
            "credential storage is not supported on {}",
            std::env::consts::OS
        )))
    }

    fn delete_secret(&self, _key: &str) -> AppResult<bool> {
        Err(dictation_types::AppError::unsupported(format!(
            "credential storage is not supported on {}",
            std::env::consts::OS
        )))
    }
}

/// Constructs the host operating system's credential store.
pub(super) fn secret_store(product: &ProductConfig) -> AppResult<Arc<dyn SecretStore>> {
    #[cfg(target_os = "macos")]
    {
        let _ = product;
        Ok(Arc::new(platform_macos::MacosSecretStore::new(
            SECRET_SERVICE,
        )?))
    }
    #[cfg(target_os = "windows")]
    {
        let _ = product;
        Ok(Arc::new(platform_windows::WindowsSecretStore::new(
            SECRET_SERVICE,
        )?))
    }
    #[cfg(target_os = "linux")]
    {
        let tuning = product.package::<platform_linux::PlatformConfig>()?.secrets;
        Ok(Arc::new(platform_linux::LinuxSecretStore::with_tuning(
            SECRET_SERVICE,
            tuning,
        )?))
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let _ = product;
        Err(AppError::unsupported(format!(
            "credential storage is not supported on {}",
            std::env::consts::OS
        )))
    }
}

/// Text injector paired with a callback that applies user-chosen paste settings.
pub(crate) struct PlatformInjector {
    injector: Arc<dyn TextInjector>,
    configure_paste: Box<dyn Fn(PasteRestoreWaits, PasteShortcut) -> AppResult<()> + Send + Sync>,
}

impl PlatformInjector {
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux", test))]
    pub(crate) fn new(
        injector: Arc<dyn TextInjector>,
        configure_paste: impl Fn(PasteRestoreWaits, PasteShortcut) -> AppResult<()>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        Self {
            injector,
            configure_paste: Box::new(configure_paste),
        }
    }

    pub(crate) fn as_text_injector(&self) -> Arc<dyn TextInjector> {
        Arc::clone(&self.injector)
    }

    pub(crate) fn configure_paste(
        &self,
        waits: PasteRestoreWaits,
        shortcut: PasteShortcut,
    ) -> AppResult<()> {
        (self.configure_paste)(waits, shortcut)
    }
}

/// Suppresses the system's own Globe key action while standalone Fn is bound as a shortcut.
pub(crate) trait GlobeGuard: Send + Sync {
    fn hold(&self) -> AppResult<()>;
    fn release(&self);
}

/// Watches other applications that intercept keyboard events so shortcut conflicts can be surfaced.
pub(crate) trait ConflictMonitor: Send + Sync {
    fn processes_watching_keys(&self) -> Vec<u32>;
    fn on_applications_changed(&self, changed: Box<dyn Fn() + Send + Sync>);
}

/// Shortcut features supported by the active platform's global hotkey backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ShortcutCapabilities {
    /// Whether bare `Escape` can be dynamically watched while recording to cancel dictation.
    pub(crate) escape_cancel: bool,
    /// Whether a lone modifier key without a main key can be bound.
    pub(crate) standalone_modifier: bool,
    /// Whether double-tap toggle trigger mode is supported.
    pub(crate) double_tap: bool,
    /// Whether mouse side buttons (back / forward) can be bound as shortcuts.
    pub(crate) mouse_side_buttons: bool,
    /// Whether left and right sides of modifier keys are distinguished independently.
    pub(crate) sided_modifiers: bool,
    /// Whether raw keyboard input can be captured natively while recording a new shortcut.
    pub(crate) native_recording: bool,
}

impl ShortcutCapabilities {
    pub(crate) const fn full() -> Self {
        Self {
            escape_cancel: true,
            standalone_modifier: true,
            double_tap: true,
            mouse_side_buttons: true,
            sided_modifiers: true,
            native_recording: true,
        }
    }

    #[cfg(any(target_os = "linux", test))]
    pub(crate) const fn wayland_portal() -> Self {
        Self {
            escape_cancel: false,
            standalone_modifier: false,
            double_tap: false,
            mouse_side_buttons: false,
            sided_modifiers: false,
            native_recording: false,
        }
    }
}

pub(crate) struct Platform {
    pub(crate) hotkeys: Arc<dyn HotkeySource>,
    pub(crate) injector: PlatformInjector,
    pub(crate) permissions: Arc<dyn PermissionProvider>,
    pub(crate) secrets: Arc<dyn SecretStore>,
    pub(crate) globe: Option<Box<dyn GlobeGuard>>,
    pub(crate) conflicts: Option<Box<dyn ConflictMonitor>>,
    pub(crate) shortcut_permission: Option<PermissionKind>,
    pub(crate) shortcuts: ShortcutCapabilities,
    /// Whether background clipboard access works without window focus (false on Wayland
    /// compositors that expose no data-control clipboard protocol).
    pub(crate) background_clipboard: bool,
    /// Paste shortcuts supported by this platform's injector, in display order.
    pub(crate) paste_shortcuts: Vec<PasteShortcut>,
    /// Whether this platform manages OS-provided speech recognition language assets.
    pub(crate) system_speech_assets: bool,
    /// Which initial-shortcut profile in `product.conf.json` new users start from in this session.
    pub(crate) initial_hotkey_platform: DesktopPlatform,
}

/// What dictation capabilities the assembled platform services provide on this OS and session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PlatformCapabilities {
    pub(crate) platform: &'static str,
    pub(crate) conflict_detection: bool,
    pub(crate) globe_key: bool,
    pub(crate) required_permissions: Vec<PermissionKind>,
    pub(crate) shortcut_permission: Option<PermissionKind>,
    pub(crate) shortcuts: ShortcutCapabilities,
    pub(crate) background_clipboard: bool,
    pub(crate) paste_shortcuts: Vec<PasteShortcut>,
    pub(crate) system_speech_assets: bool,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn capabilities_for(
    platform: &'static str,
    permissions: &dyn PermissionProvider,
    globe: Option<&dyn GlobeGuard>,
    conflicts: Option<&dyn ConflictMonitor>,
    shortcut_permission: Option<PermissionKind>,
    shortcuts: ShortcutCapabilities,
    background_clipboard: bool,
    paste_shortcuts: Vec<PasteShortcut>,
    system_speech_assets: bool,
) -> AppResult<PlatformCapabilities> {
    let required_permissions: Vec<PermissionKind> = permissions
        .permissions()?
        .permissions
        .into_iter()
        .map(|(kind, _)| kind)
        .collect();
    let shortcut_permission =
        shortcut_permission.filter(|kind| required_permissions.contains(kind));
    Ok(PlatformCapabilities {
        platform,
        conflict_detection: conflicts.is_some(),
        globe_key: globe.is_some(),
        required_permissions,
        shortcut_permission,
        shortcuts,
        background_clipboard,
        paste_shortcuts,
        system_speech_assets,
    })
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn capabilities(
    permissions: &dyn PermissionProvider,
    globe: Option<&dyn GlobeGuard>,
    conflicts: Option<&dyn ConflictMonitor>,
    shortcut_permission: Option<PermissionKind>,
    shortcuts: ShortcutCapabilities,
    background_clipboard: bool,
    paste_shortcuts: Vec<PasteShortcut>,
    system_speech_assets: bool,
) -> AppResult<PlatformCapabilities> {
    capabilities_for(
        std::env::consts::OS,
        permissions,
        globe,
        conflicts,
        shortcut_permission,
        shortcuts,
        background_clipboard,
        paste_shortcuts,
        system_speech_assets,
    )
}

#[cfg(test)]
impl Platform {
    pub(crate) fn capabilities(&self) -> AppResult<PlatformCapabilities> {
        capabilities(
            &*self.permissions,
            self.globe.as_deref(),
            self.conflicts.as_deref(),
            self.shortcut_permission,
            self.shortcuts,
            self.background_clipboard,
            self.paste_shortcuts.clone(),
            self.system_speech_assets,
        )
    }
}

pub(crate) fn new(product: &ProductConfig, app_data_dir: &Path) -> AppResult<Platform> {
    #[cfg(target_os = "macos")]
    {
        macos::new(product, app_data_dir)
    }
    #[cfg(target_os = "windows")]
    {
        let _ = app_data_dir;
        windows::new(product)
    }
    #[cfg(target_os = "linux")]
    {
        linux::new(product, app_data_dir)
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let _ = (product, app_data_dir);
        Err(AppError::unsupported(format!(
            "dictation is not supported on {}",
            std::env::consts::OS
        )))
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
