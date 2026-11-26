use std::sync::Arc;

use dictation_api::ShortcutListener;
use dictation_types::{
    AppError, ErrorKind, HotkeyBinding, InsertMethod, InsertOutcome, PermissionReport,
    PermissionStatus, SecretString, ShortcutId,
};

use super::*;

struct StubHotkeys;

impl HotkeySource for StubHotkeys {
    fn register(&self, _binding: HotkeyBinding) -> AppResult<()> {
        Ok(())
    }

    fn unregister(&self, _id: &ShortcutId) -> AppResult<bool> {
        Ok(false)
    }

    fn clear(&self) -> AppResult<()> {
        Ok(())
    }

    fn list_bindings(&self) -> AppResult<Vec<HotkeyBinding>> {
        Ok(Vec::new())
    }

    fn listen(&self, _listener: ShortcutListener) -> AppResult<()> {
        Ok(())
    }

    fn stop_listening(&self) -> AppResult<()> {
        Ok(())
    }
}

struct StubInjector;

impl TextInjector for StubInjector {
    fn insert(&self, _text: &str, method: InsertMethod) -> AppResult<InsertOutcome> {
        Ok(InsertOutcome::success(method))
    }
}

struct StubPermissions(AppResult<PermissionReport>);

impl PermissionProvider for StubPermissions {
    fn permissions(&self) -> AppResult<PermissionReport> {
        self.0.clone()
    }

    fn request(&self, _kind: PermissionKind) -> AppResult<()> {
        Ok(())
    }

    fn open_settings(&self, _kind: PermissionKind) -> AppResult<()> {
        Ok(())
    }
}

struct StubGlobeGuard;

impl GlobeGuard for StubGlobeGuard {
    fn hold(&self) -> AppResult<()> {
        Ok(())
    }

    fn release(&self) {}
}

struct StubConflictMonitor;

impl ConflictMonitor for StubConflictMonitor {
    fn processes_watching_keys(&self) -> Vec<u32> {
        Vec::new()
    }

    fn on_applications_changed(&self, _changed: Box<dyn Fn() + Send + Sync>) {}
}

#[test]
fn capabilities_reflect_presence_of_services_permissions_and_session_limits() {
    let macos_permissions = StubPermissions(Ok(PermissionReport::new(vec![
        (PermissionKind::Microphone, PermissionStatus::Granted),
        (PermissionKind::Accessibility, PermissionStatus::Denied),
    ])));
    let globe = StubGlobeGuard;
    let conflicts = StubConflictMonitor;
    let macos = capabilities_for(
        "macos",
        &macos_permissions,
        Some(&globe),
        Some(&conflicts),
        Some(PermissionKind::Accessibility),
        ShortcutCapabilities::full(),
        true,
        vec![PasteShortcut::Standard],
        true,
    )
    .unwrap();
    assert_eq!(
        macos,
        PlatformCapabilities {
            platform: "macos",
            conflict_detection: true,
            globe_key: true,
            required_permissions: vec![PermissionKind::Microphone, PermissionKind::Accessibility],
            shortcut_permission: Some(PermissionKind::Accessibility),
            shortcuts: ShortcutCapabilities::full(),
            background_clipboard: true,
            paste_shortcuts: vec![PasteShortcut::Standard],
            system_speech_assets: true,
        }
    );

    let windows_permissions = StubPermissions(Ok(PermissionReport::new(vec![(
        PermissionKind::Microphone,
        PermissionStatus::Granted,
    )])));
    let all_paste = vec![
        PasteShortcut::Standard,
        PasteShortcut::CtrlShiftV,
        PasteShortcut::ShiftInsert,
    ];
    let windows = capabilities_for(
        "windows",
        &windows_permissions,
        None,
        None,
        None,
        ShortcutCapabilities::full(),
        true,
        all_paste.clone(),
        false,
    )
    .unwrap();
    assert_eq!(
        windows,
        PlatformCapabilities {
            platform: "windows",
            conflict_detection: false,
            globe_key: false,
            required_permissions: vec![PermissionKind::Microphone],
            shortcut_permission: None,
            shortcuts: ShortcutCapabilities::full(),
            background_clipboard: true,
            paste_shortcuts: all_paste.clone(),
            system_speech_assets: false,
        }
    );

    let linux_permissions = StubPermissions(Ok(PermissionReport::default()));
    let linux_wayland = capabilities_for(
        "linux",
        &linux_permissions,
        None,
        None,
        Some(PermissionKind::Accessibility),
        ShortcutCapabilities::wayland_portal(),
        false,
        all_paste.clone(),
        false,
    )
    .unwrap();
    assert_eq!(
        linux_wayland,
        PlatformCapabilities {
            platform: "linux",
            conflict_detection: false,
            globe_key: false,
            required_permissions: Vec::new(),
            shortcut_permission: None,
            shortcuts: ShortcutCapabilities::wayland_portal(),
            background_clipboard: false,
            paste_shortcuts: all_paste,
            system_speech_assets: false,
        }
    );
}

#[test]
fn platform_struct_derives_capabilities_from_its_services() {
    let paste_shortcuts = vec![
        PasteShortcut::Standard,
        PasteShortcut::CtrlShiftV,
        PasteShortcut::ShiftInsert,
    ];
    let platform = Platform {
        hotkeys: Arc::new(StubHotkeys),
        injector: PlatformInjector::new(Arc::new(StubInjector), |_, _| Ok(())),
        permissions: Arc::new(StubPermissions(Ok(PermissionReport::new(vec![(
            PermissionKind::Microphone,
            PermissionStatus::Granted,
        )])))),
        secrets: Arc::new(UnsupportedSecretStore),
        globe: Some(Box::new(StubGlobeGuard)),
        conflicts: None,
        shortcut_permission: None,
        shortcuts: ShortcutCapabilities::wayland_portal(),
        background_clipboard: false,
        paste_shortcuts: paste_shortcuts.clone(),
        system_speech_assets: false,
        initial_hotkey_platform: DesktopPlatform::LinuxWayland,
    };
    let caps = platform.capabilities().unwrap();
    assert_eq!(caps.platform, std::env::consts::OS);
    assert!(!caps.conflict_detection);
    assert!(caps.globe_key);
    assert_eq!(caps.required_permissions, vec![PermissionKind::Microphone]);
    assert_eq!(caps.shortcut_permission, None);
    assert_eq!(caps.shortcuts, ShortcutCapabilities::wayland_portal());
    assert!(!caps.background_clipboard);
    assert_eq!(caps.paste_shortcuts, paste_shortcuts);
    assert!(!caps.system_speech_assets);
}

#[test]
fn capabilities_propagate_permission_provider_errors() {
    let failing = StubPermissions(Err(AppError::internal("permission query failed")));
    let error = capabilities_for(
        "windows",
        &failing,
        None,
        None,
        None,
        ShortcutCapabilities::full(),
        true,
        vec![PasteShortcut::Standard],
        false,
    )
    .unwrap_err();
    assert_eq!(error.kind, ErrorKind::Internal);
}

#[test]
fn secret_service_matches_bundle_identifier_and_host_secret_store_constructs() {
    let tauri_conf: serde_json::Value =
        serde_json::from_str(include_str!("../../../tauri.conf.json")).unwrap();
    assert_eq!(tauri_conf["identifier"].as_str(), Some(SECRET_SERVICE));

    let product = ProductConfig::from_json(super::super::PRODUCT_FILE).unwrap();
    let _store = secret_store(&product).expect("host desktop platform constructs a secret store");

    let unsupported = UnsupportedSecretStore;
    assert_eq!(
        unsupported.get_secret("k").unwrap_err().kind,
        ErrorKind::Unsupported
    );
    assert_eq!(
        unsupported.has_secret("k").unwrap_err().kind,
        ErrorKind::Unsupported
    );
    assert_eq!(
        unsupported
            .set_secret("k", SecretString::new("v"))
            .unwrap_err()
            .kind,
        ErrorKind::Unsupported
    );
    assert_eq!(
        unsupported.delete_secret("k").unwrap_err().kind,
        ErrorKind::Unsupported
    );
}
