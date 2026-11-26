//! Windows dictation platform services.

use std::sync::Arc;

use configuration::{DesktopPlatform, ProductConfig};
use dictation_api::{HotkeySource, PermissionProvider, TextInjector};
use dictation_types::{AppResult, PasteRestoreWaits};
use platform_windows::{
    InsertionTuning, PlatformConfig, SUPPORTED_PASTE_SHORTCUTS, WindowsHotkeySource,
    WindowsPermissions, WindowsTextInjector,
};

use super::{Platform, PlatformInjector, ShortcutCapabilities};

fn tuning_with_waits(base: &InsertionTuning, waits: PasteRestoreWaits) -> InsertionTuning {
    let mut tuning = base.clone();
    if let Some(ms) = waits.quiet_after_read_ms {
        tuning.restore_quiet_after_read_ms = ms;
    }
    if let Some(ms) = waits.unread_timeout_ms {
        tuning.restore_unread_timeout_ms = ms;
    }
    if let Some(ms) = waits.after_failed_paste_ms {
        tuning.restore_after_failed_paste_ms = ms;
    }
    tuning
}

pub(super) fn new(product: &ProductConfig) -> AppResult<Platform> {
    let config = product.package::<PlatformConfig>()?;
    let hotkeys = WindowsHotkeySource::with_tuning(config.hotkeys)?;
    let base_insertion = config.insertion;
    let initial_paste_shortcut = product
        .initial_settings
        .paste_shortcut
        .for_platform(DesktopPlatform::Windows);
    let injector = Arc::new(WindowsTextInjector::new(
        base_insertion.clone(),
        initial_paste_shortcut,
    ));
    injector.set_self_accepts_input(crate::is_editable_focused);
    let tuning_injector = Arc::clone(&injector);
    let platform_injector =
        PlatformInjector::new(injector as Arc<dyn TextInjector>, move |waits, shortcut| {
            let tuning = tuning_with_waits(&base_insertion, waits);
            tuning.validate()?;
            tuning_injector.set_paste_shortcut(shortcut);
            tuning_injector.set_tuning(tuning);
            Ok(())
        });
    let secrets = super::secret_store(product)?;
    Ok(Platform {
        hotkeys: Arc::new(hotkeys) as Arc<dyn HotkeySource>,
        injector: platform_injector,
        permissions: Arc::new(WindowsPermissions) as Arc<dyn PermissionProvider>,
        secrets,
        globe: None,
        conflicts: None,
        shortcut_permission: None,
        shortcuts: ShortcutCapabilities::full(),
        background_clipboard: true,
        paste_shortcuts: SUPPORTED_PASTE_SHORTCUTS.to_vec(),
        system_speech_assets: false,
        initial_hotkey_platform: DesktopPlatform::Windows,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tuning_with_waits_overrides_only_specified_waits() {
        let base = PlatformConfig::bundled().unwrap().insertion;
        assert_eq!(tuning_with_waits(&base, PasteRestoreWaits::default()), base);

        let quiet = base.restore_quiet_after_read_ms + 1;
        let unread = base.restore_unread_timeout_ms + 2;
        let failed = base.restore_after_failed_paste_ms + 1;

        let partial = tuning_with_waits(
            &base,
            PasteRestoreWaits {
                quiet_after_read_ms: Some(quiet),
                unread_timeout_ms: None,
                after_failed_paste_ms: Some(failed),
            },
        );
        assert_eq!(partial.restore_quiet_after_read_ms, quiet);
        assert_eq!(
            partial.restore_unread_timeout_ms,
            base.restore_unread_timeout_ms
        );
        assert_eq!(partial.restore_after_failed_paste_ms, failed);
        assert_eq!(
            partial.replace_key_interval_ms,
            base.replace_key_interval_ms
        );
        assert_eq!(
            partial.clipboard_open_attempts,
            base.clipboard_open_attempts
        );
        assert_eq!(
            partial.clipboard_open_retry_interval_ms,
            base.clipboard_open_retry_interval_ms
        );
        assert_eq!(
            partial.typing_chunk_code_units,
            base.typing_chunk_code_units
        );

        let unread_only = tuning_with_waits(
            &base,
            PasteRestoreWaits {
                quiet_after_read_ms: None,
                unread_timeout_ms: Some(unread),
                after_failed_paste_ms: None,
            },
        );
        assert_eq!(
            unread_only.restore_quiet_after_read_ms,
            base.restore_quiet_after_read_ms
        );
        assert_eq!(unread_only.restore_unread_timeout_ms, unread);
        assert_eq!(
            unread_only.restore_after_failed_paste_ms,
            base.restore_after_failed_paste_ms
        );
    }
}
