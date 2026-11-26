//! macOS dictation platform services.

use std::path::Path;
use std::sync::Arc;

use configuration::{DesktopPlatform, ProductConfig};
use dictation_api::{HotkeySource, PermissionProvider, TextInjector};
use dictation_types::{AppResult, PasteRestoreWaits, PermissionKind};
use platform_macos::{
    GlobeAction, InsertionTuning, MacosFnUsage, MacosHotkeySource, MacosPermissions,
    MacosTextInjector, PlatformConfig, SUPPORTED_PASTE_SHORTCUTS,
};

use super::{ConflictMonitor, GlobeGuard, Platform, PlatformInjector, ShortcutCapabilities};

/// Where the user's own Globe key setting is kept while it is held.
const GLOBE_RECORD: &str = "globe-key.json";

struct MacosGlobeGuard(GlobeAction<MacosFnUsage>);

impl GlobeGuard for MacosGlobeGuard {
    fn hold(&self) -> AppResult<()> {
        self.0.hold()
    }

    fn release(&self) {
        self.0.release();
    }
}

struct MacosConflictMonitor;

impl ConflictMonitor for MacosConflictMonitor {
    fn processes_watching_keys(&self) -> Vec<u32> {
        platform_macos::processes_watching_keys()
    }

    fn on_applications_changed(&self, changed: Box<dyn Fn() + Send + Sync>) {
        platform_macos::on_applications_changed(changed);
    }
}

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

pub(super) fn new(product: &ProductConfig, app_data_dir: &Path) -> AppResult<Platform> {
    let base_insertion = product.package::<PlatformConfig>()?.insertion;
    let initial_paste_shortcut = product
        .initial_settings
        .paste_shortcut
        .for_platform(DesktopPlatform::Macos);
    let injector = Arc::new(MacosTextInjector::new(
        base_insertion.clone(),
        initial_paste_shortcut,
    )?);
    injector.set_self_accepts_input(crate::is_editable_focused);
    let tuning_injector = Arc::clone(&injector);
    let platform_injector =
        PlatformInjector::new(injector as Arc<dyn TextInjector>, move |waits, shortcut| {
            let tuning = tuning_with_waits(&base_insertion, waits);
            tuning.validate()?;
            tuning_injector.set_paste_shortcut(shortcut)?;
            tuning_injector.set_tuning(tuning);
            Ok(())
        });
    let globe = GlobeAction::new(MacosFnUsage::new(), app_data_dir.join(GLOBE_RECORD));
    let secrets = super::secret_store(product)?;
    Ok(Platform {
        hotkeys: Arc::new(MacosHotkeySource::new()) as Arc<dyn HotkeySource>,
        injector: platform_injector,
        permissions: Arc::new(MacosPermissions) as Arc<dyn PermissionProvider>,
        secrets,
        globe: Some(Box::new(MacosGlobeGuard(globe))),
        conflicts: Some(Box::new(MacosConflictMonitor)),
        shortcut_permission: Some(PermissionKind::Accessibility),
        shortcuts: ShortcutCapabilities::full(),
        background_clipboard: true,
        paste_shortcuts: SUPPORTED_PASTE_SHORTCUTS.to_vec(),
        system_speech_assets: true,
        initial_hotkey_platform: DesktopPlatform::Macos,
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

    #[test]
    fn macos_platform_exposes_expected_capabilities() {
        let product = ProductConfig::from_json(super::super::super::PRODUCT_FILE).unwrap();
        let platform = new(&product, Path::new("")).unwrap();
        let caps = platform.capabilities().unwrap();
        assert_eq!(caps.platform, "macos");
        assert!(caps.conflict_detection);
        assert!(caps.globe_key);
        assert_eq!(
            caps.required_permissions,
            vec![PermissionKind::Microphone, PermissionKind::Accessibility]
        );
        assert_eq!(
            caps.shortcut_permission,
            Some(PermissionKind::Accessibility)
        );
        assert_eq!(caps.shortcuts, ShortcutCapabilities::full());
        assert!(caps.background_clipboard);
        assert_eq!(
            caps.paste_shortcuts,
            vec![dictation_types::PasteShortcut::Standard]
        );
        assert!(caps.system_speech_assets);
        assert_eq!(platform.initial_hotkey_platform, DesktopPlatform::Macos);

        assert_eq!(
            platform
                .injector
                .configure_paste(
                    PasteRestoreWaits::default(),
                    dictation_types::PasteShortcut::CtrlShiftV,
                )
                .unwrap_err()
                .kind,
            dictation_types::ErrorKind::Unsupported
        );
    }
}
