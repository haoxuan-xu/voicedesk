//! Linux dictation platform services, dispatched at runtime between X11 and Wayland sessions.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use configuration::{DesktopPlatform, ProductConfig};
use dictation_api::{HotkeySource, PermissionProvider, TextInjector};
use dictation_types::{AppError, AppResult, PasteRestoreWaits, ShortcutId};
use platform_linux::{
    DisplayServer, InsertionTuning, LinuxPermissions, PlatformConfig, SUPPORTED_PASTE_SHORTCUTS,
    WaylandClipboardSupport, WaylandHotkeySource, WaylandTextInjector, X11HotkeySource,
    X11TextInjector, current_display_server,
};

use super::super::saved::{ASK_SHORTCUT_ID, DICTATE_SHORTCUT_ID, TRANSLATE_SHORTCUT_ID};
use super::{Platform, PlatformInjector, ShortcutCapabilities};

/// Filename inside the application data directory where the Wayland remote-desktop restore token
/// is kept across restarts.
const WAYLAND_RESTORE_TOKEN: &str = "wayland-remote-desktop-token";

fn restore_token_path(app_data_dir: &Path) -> PathBuf {
    app_data_dir.join(WAYLAND_RESTORE_TOKEN)
}

fn portal_shortcut_description(id: &ShortcutId) -> String {
    match id.as_str() {
        DICTATE_SHORTCUT_ID => crate::i18n::text("shortcuts.dictate", &[]),
        TRANSLATE_SHORTCUT_ID => crate::i18n::text("shortcuts.translate", &[]),
        ASK_SHORTCUT_ID => crate::i18n::text("shortcuts.ask", &[]),
        other => crate::i18n::text("shortcuts.other", &[("id", other)]),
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

fn assemble_x11(product: &ProductConfig, config: PlatformConfig) -> AppResult<Platform> {
    let hotkeys = Arc::new(X11HotkeySource::with_tuning(config.x11)?) as Arc<dyn HotkeySource>;
    let base_insertion = config.insertion;
    let initial_paste_shortcut = product
        .initial_settings
        .paste_shortcut
        .for_platform(DesktopPlatform::Linux);
    let injector = Arc::new(X11TextInjector::with_tuning(
        base_insertion.clone(),
        initial_paste_shortcut,
    )?);
    injector.set_self_accepts_input(crate::is_editable_focused);
    let tuning_injector = Arc::clone(&injector);
    let platform_injector =
        PlatformInjector::new(injector as Arc<dyn TextInjector>, move |waits, shortcut| {
            let tuning = tuning_with_waits(&base_insertion, waits);
            tuning.validate()?;
            tuning_injector.set_paste_shortcut(shortcut);
            tuning_injector.set_tuning(tuning)
        });
    let secrets = super::secret_store(product)?;
    Ok(Platform {
        hotkeys,
        injector: platform_injector,
        permissions: Arc::new(LinuxPermissions::for_display_server(DisplayServer::X11))
            as Arc<dyn PermissionProvider>,
        secrets,
        globe: None,
        conflicts: None,
        shortcut_permission: None,
        shortcuts: ShortcutCapabilities::full(),
        background_clipboard: true,
        paste_shortcuts: SUPPORTED_PASTE_SHORTCUTS.to_vec(),
        system_speech_assets: false,
        initial_hotkey_platform: DesktopPlatform::Linux,
    })
}

fn assemble_wayland(
    product: &ProductConfig,
    config: PlatformConfig,
    app_data_dir: &Path,
) -> AppResult<Platform> {
    let hotkeys = Arc::new(WaylandHotkeySource::with_tuning(config.wayland)?);
    hotkeys.set_shortcut_description(portal_shortcut_description);
    let hotkeys = hotkeys as Arc<dyn HotkeySource>;
    let base_insertion = config.insertion;
    let initial_paste_shortcut = product
        .initial_settings
        .paste_shortcut
        .for_platform(DesktopPlatform::LinuxWayland);
    let token_path = restore_token_path(app_data_dir);
    let injector = Arc::new(WaylandTextInjector::with_tuning(
        base_insertion.clone(),
        config.wayland,
        initial_paste_shortcut,
        Some(token_path),
    )?);
    injector.set_foreground_is_self(crate::is_main_window_focused);
    injector.set_self_accepts_input(crate::is_editable_focused);
    let background_clipboard = injector.clipboard_support() != WaylandClipboardSupport::Unavailable;
    let tuning_injector = Arc::clone(&injector);
    let platform_injector =
        PlatformInjector::new(injector as Arc<dyn TextInjector>, move |waits, shortcut| {
            let tuning = tuning_with_waits(&base_insertion, waits);
            tuning.validate()?;
            tuning_injector.set_paste_shortcut(shortcut);
            tuning_injector.set_tuning(tuning)
        });
    let secrets = super::secret_store(product)?;
    Ok(Platform {
        hotkeys,
        injector: platform_injector,
        permissions: Arc::new(LinuxPermissions::for_display_server(DisplayServer::Wayland))
            as Arc<dyn PermissionProvider>,
        secrets,
        globe: None,
        conflicts: None,
        shortcut_permission: None,
        shortcuts: ShortcutCapabilities::wayland_portal(),
        background_clipboard,
        paste_shortcuts: SUPPORTED_PASTE_SHORTCUTS.to_vec(),
        system_speech_assets: false,
        initial_hotkey_platform: DesktopPlatform::LinuxWayland,
    })
}

fn assemble_for(
    session: DisplayServer,
    product: &ProductConfig,
    app_data_dir: &Path,
) -> AppResult<Platform> {
    let config = product.package::<PlatformConfig>()?;
    match session {
        DisplayServer::X11 => assemble_x11(product, config),
        DisplayServer::Wayland => assemble_wayland(product, config, app_data_dir),
        DisplayServer::Unknown => Err(AppError::unsupported(
            "no supported Linux display session (X11 or Wayland) is available",
        )),
    }
}

pub(super) fn new(product: &ProductConfig, app_data_dir: &Path) -> AppResult<Platform> {
    assemble_for(current_display_server(), product, app_data_dir)
}

#[cfg(test)]
mod tests {
    use dictation_types::ErrorKind;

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
        assert_eq!(partial.typing_key_interval_ms, base.typing_key_interval_ms);
        assert_eq!(
            partial.max_restore_target_bytes,
            base.max_restore_target_bytes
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
    fn restore_token_path_places_file_inside_app_data_dir() {
        let dir = Path::new("voicedeck-app-data");
        assert_eq!(
            restore_token_path(dir),
            dir.join("wayland-remote-desktop-token")
        );
    }

    #[test]
    fn portal_shortcut_description_resolves_translated_labels_from_locales() {
        assert_eq!(
            portal_shortcut_description(&ShortcutId::new("dictate")),
            crate::i18n::text("shortcuts.dictate", &[])
        );
        assert_ne!(
            portal_shortcut_description(&ShortcutId::new("dictate")),
            "shortcuts.dictate"
        );
        assert_eq!(
            portal_shortcut_description(&ShortcutId::new("translate")),
            crate::i18n::text("shortcuts.translate", &[])
        );
        assert_ne!(
            portal_shortcut_description(&ShortcutId::new("translate")),
            "shortcuts.translate"
        );
        let custom = portal_shortcut_description(&ShortcutId::new("custom-mode"));
        assert!(custom.contains("custom-mode"), "{custom}");
        assert_ne!(custom, "shortcuts.other");

        let en: serde_json::Value =
            serde_json::from_str(include_str!("../../../../src/i18n/locales/en.json")).unwrap();
        let zh_cn: serde_json::Value =
            serde_json::from_str(include_str!("../../../../src/i18n/locales/zh-CN.json")).unwrap();
        let zh_tw: serde_json::Value =
            serde_json::from_str(include_str!("../../../../src/i18n/locales/zh-TW.json")).unwrap();
        for parsed in [&en, &zh_cn, &zh_tw] {
            let shortcuts = &parsed["native"]["shortcuts"];
            assert!(
                shortcuts["dictate"]
                    .as_str()
                    .is_some_and(|text| !text.trim().is_empty())
            );
            assert!(
                shortcuts["translate"]
                    .as_str()
                    .is_some_and(|text| !text.trim().is_empty())
            );
            assert!(
                shortcuts["other"]
                    .as_str()
                    .is_some_and(|text| text.contains("{{id}}"))
            );
        }
        assert_ne!(
            zh_tw["native"]["shortcuts"]["dictate"],
            zh_cn["native"]["shortcuts"]["dictate"]
        );
        assert_ne!(
            zh_tw["native"]["shortcuts"]["dictate"],
            en["native"]["shortcuts"]["dictate"]
        );
        assert_ne!(
            zh_tw["native"]["shortcuts"]["translate"],
            zh_cn["native"]["shortcuts"]["translate"]
        );
    }

    #[test]
    fn unknown_display_server_returns_unsupported_without_guessing() {
        let product = ProductConfig::from_json(super::super::super::PRODUCT_FILE).unwrap();
        let error = assemble_for(
            DisplayServer::Unknown,
            &product,
            Path::new("voicedeck-app-data"),
        )
        .err()
        .expect("unknown display server must fail");
        assert_eq!(error.kind, ErrorKind::Unsupported);
    }

    #[test]
    fn live_session_assembly_matches_active_display_server() {
        use dictation_types::{
            HotkeyBinding, HotkeyTriggerMode, InsertMethod, KeyCode, ShortcutId,
        };

        let product = ProductConfig::from_json(super::super::super::PRODUCT_FILE).unwrap();
        let data_dir = std::env::temp_dir().join("voicedeck-linux-platform-test");
        match current_display_server() {
            DisplayServer::Unknown => {
                let err = new(&product, &data_dir).err().expect("must fail");
                assert_eq!(err.kind, ErrorKind::Unsupported);
            }
            DisplayServer::X11 => {
                let platform =
                    new(&product, &data_dir).expect("X11 session with live display must assemble");
                let caps = platform.capabilities().unwrap();
                assert_eq!(caps.platform, "linux");
                assert!(!caps.conflict_detection);
                assert!(!caps.globe_key);
                assert!(caps.required_permissions.is_empty());
                assert_eq!(caps.shortcut_permission, None);
                assert_eq!(caps.shortcuts, ShortcutCapabilities::full());
                assert!(caps.background_clipboard);
                assert_eq!(caps.paste_shortcuts, SUPPORTED_PASTE_SHORTCUTS.to_vec());
                assert!(!caps.system_speech_assets);
                assert_eq!(platform.initial_hotkey_platform, DesktopPlatform::Linux);

                for initial in product
                    .initial_settings
                    .hotkeys
                    .for_platform(DesktopPlatform::Linux)
                {
                    platform.hotkeys.register(initial.clone()).unwrap();
                }
                platform.hotkeys.listen(Box::new(|_| {})).unwrap();
                platform.hotkeys.stop_listening().unwrap();

                let outcome = platform
                    .injector
                    .as_text_injector()
                    .insert("hello x11", InsertMethod::CopyOnly)
                    .unwrap();
                assert_eq!(outcome.method_used, InsertMethod::CopyOnly);

                platform
                    .injector
                    .configure_paste(
                        PasteRestoreWaits::default(),
                        dictation_types::PasteShortcut::CtrlShiftV,
                    )
                    .unwrap();

                let zero_wait = platform.injector.configure_paste(
                    PasteRestoreWaits {
                        quiet_after_read_ms: Some(0),
                        unread_timeout_ms: None,
                        after_failed_paste_ms: None,
                    },
                    dictation_types::PasteShortcut::Standard,
                );
                assert_eq!(zero_wait.unwrap_err().kind, ErrorKind::Validation);
            }
            DisplayServer::Wayland => match new(&product, &data_dir) {
                Ok(platform) => {
                    let caps = platform.capabilities().unwrap();
                    assert_eq!(caps.platform, "linux");
                    assert!(!caps.conflict_detection);
                    assert!(!caps.globe_key);
                    assert!(caps.required_permissions.is_empty());
                    assert_eq!(caps.shortcut_permission, None);
                    assert_eq!(caps.shortcuts, ShortcutCapabilities::wayland_portal());
                    assert_eq!(caps.paste_shortcuts, SUPPORTED_PASTE_SHORTCUTS.to_vec());
                    assert!(!caps.system_speech_assets);
                    assert_eq!(
                        platform.initial_hotkey_platform,
                        DesktopPlatform::LinuxWayland
                    );

                    for wayland_initial in product
                        .initial_settings
                        .hotkeys
                        .for_platform(DesktopPlatform::LinuxWayland)
                    {
                        platform.hotkeys.register(wayland_initial.clone()).unwrap();
                    }

                    let x11_initial = &product
                        .initial_settings
                        .hotkeys
                        .for_platform(DesktopPlatform::Linux)[0];
                    assert_eq!(
                        platform
                            .hotkeys
                            .register(x11_initial.clone())
                            .unwrap_err()
                            .kind,
                        ErrorKind::Validation
                    );
                    let bare_escape = HotkeyBinding {
                        id: ShortcutId::new("cancel-dictation"),
                        modifiers: Vec::new(),
                        key: Some(KeyCode::Escape),
                        trigger_mode: HotkeyTriggerMode::ToggleOnPress,
                        mode_id: None,
                    };
                    assert_eq!(
                        platform.hotkeys.register(bare_escape).unwrap_err().kind,
                        ErrorKind::Validation
                    );
                }
                Err(err) => {
                    assert_eq!(err.kind, ErrorKind::Unsupported, "{err}");
                }
            },
        }
    }
}
