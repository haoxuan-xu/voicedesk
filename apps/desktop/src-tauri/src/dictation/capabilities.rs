//! Reports the host platform's dictation capabilities to the frontend.

use dictation_types::PasteShortcut;
use serde::Serialize;

use super::platform::{
    self, ConflictMonitor, GlobeGuard, PlatformCapabilities, ShortcutCapabilities,
};
use super::*;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PlatformCapabilitiesView {
    pub(crate) platform: &'static str,
    pub(crate) conflict_detection: bool,
    pub(crate) globe_key: bool,
    pub(crate) required_permissions: Vec<&'static str>,
    pub(crate) shortcut_permission: Option<&'static str>,
    pub(crate) shortcuts: ShortcutCapabilities,
    pub(crate) background_clipboard: bool,
    pub(crate) paste_shortcuts: Vec<&'static str>,
    pub(crate) system_speech_assets: bool,
}

impl From<&PlatformCapabilities> for PlatformCapabilitiesView {
    fn from(capabilities: &PlatformCapabilities) -> Self {
        Self {
            platform: capabilities.platform,
            conflict_detection: capabilities.conflict_detection,
            globe_key: capabilities.globe_key,
            required_permissions: capabilities
                .required_permissions
                .iter()
                .map(|kind| views::permission_name(*kind))
                .collect(),
            shortcut_permission: capabilities.shortcut_permission.map(views::permission_name),
            shortcuts: capabilities.shortcuts,
            background_clipboard: capabilities.background_clipboard,
            paste_shortcuts: capabilities
                .paste_shortcuts
                .iter()
                .map(PasteShortcut::as_str)
                .collect(),
            system_speech_assets: capabilities.system_speech_assets,
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn capabilities_view(
    permissions: &dyn PermissionProvider,
    globe: Option<&dyn GlobeGuard>,
    conflicts: Option<&dyn ConflictMonitor>,
    shortcut_permission: Option<PermissionKind>,
    shortcuts: ShortcutCapabilities,
    background_clipboard: bool,
    paste_shortcuts: Vec<PasteShortcut>,
    system_speech_assets: bool,
) -> Result<PlatformCapabilitiesView, Problem> {
    let capabilities = platform::capabilities(
        permissions,
        globe,
        conflicts,
        shortcut_permission,
        shortcuts,
        background_clipboard,
        paste_shortcuts,
        system_speech_assets,
    )
    .map_err(problem)?;
    Ok(PlatformCapabilitiesView::from(&capabilities))
}

#[tauri::command]
pub(crate) fn platform_capabilities(app: AppHandle) -> Result<PlatformCapabilitiesView, Problem> {
    let dictation = state(&app)?;
    capabilities_view(
        &*dictation.permissions,
        dictation.globe.as_deref(),
        dictation.conflicts.as_deref(),
        dictation.shortcut_permission,
        dictation.shortcuts,
        dictation.background_clipboard,
        dictation.paste_shortcuts.clone(),
        dictation.system_speech_assets,
    )
}

#[cfg(test)]
mod tests {
    use dictation_types::{PermissionReport, PermissionStatus};
    use serde_json::json;

    use super::*;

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
    fn serializes_macos_windows_and_linux_capability_views() {
        let macos = PlatformCapabilities {
            platform: "macos",
            conflict_detection: true,
            globe_key: true,
            required_permissions: vec![PermissionKind::Microphone, PermissionKind::Accessibility],
            shortcut_permission: Some(PermissionKind::Accessibility),
            shortcuts: ShortcutCapabilities::full(),
            background_clipboard: true,
            paste_shortcuts: vec![PasteShortcut::Standard],
            system_speech_assets: true,
        };
        assert_eq!(
            serde_json::to_value(PlatformCapabilitiesView::from(&macos)).unwrap(),
            json!({
                "platform": "macos",
                "conflictDetection": true,
                "globeKey": true,
                "requiredPermissions": ["microphone", "accessibility"],
                "shortcutPermission": "accessibility",
                "shortcuts": {
                    "escapeCancel": true,
                    "standaloneModifier": true,
                    "doubleTap": true,
                    "mouseSideButtons": true,
                    "sidedModifiers": true,
                    "nativeRecording": true,
                },
                "backgroundClipboard": true,
                "pasteShortcuts": ["standard"],
                "systemSpeechAssets": true,
            })
        );

        let all_paste = vec![
            PasteShortcut::Standard,
            PasteShortcut::CtrlShiftV,
            PasteShortcut::ShiftInsert,
        ];
        let windows = PlatformCapabilities {
            platform: "windows",
            conflict_detection: false,
            globe_key: false,
            required_permissions: vec![PermissionKind::Microphone],
            shortcut_permission: None,
            shortcuts: ShortcutCapabilities::full(),
            background_clipboard: true,
            paste_shortcuts: all_paste.clone(),
            system_speech_assets: false,
        };
        assert_eq!(
            serde_json::to_value(PlatformCapabilitiesView::from(&windows)).unwrap(),
            json!({
                "platform": "windows",
                "conflictDetection": false,
                "globeKey": false,
                "requiredPermissions": ["microphone"],
                "shortcutPermission": null,
                "shortcuts": {
                    "escapeCancel": true,
                    "standaloneModifier": true,
                    "doubleTap": true,
                    "mouseSideButtons": true,
                    "sidedModifiers": true,
                    "nativeRecording": true,
                },
                "backgroundClipboard": true,
                "pasteShortcuts": ["standard", "ctrl-shift-v", "shift-insert"],
                "systemSpeechAssets": false,
            })
        );

        let linux_wayland = PlatformCapabilities {
            platform: "linux",
            conflict_detection: false,
            globe_key: false,
            required_permissions: Vec::new(),
            shortcut_permission: None,
            shortcuts: ShortcutCapabilities::wayland_portal(),
            background_clipboard: false,
            paste_shortcuts: all_paste,
            system_speech_assets: false,
        };
        assert_eq!(
            serde_json::to_value(PlatformCapabilitiesView::from(&linux_wayland)).unwrap(),
            json!({
                "platform": "linux",
                "conflictDetection": false,
                "globeKey": false,
                "requiredPermissions": [],
                "shortcutPermission": null,
                "shortcuts": {
                    "escapeCancel": false,
                    "standaloneModifier": false,
                    "doubleTap": false,
                    "mouseSideButtons": false,
                    "sidedModifiers": false,
                    "nativeRecording": false,
                },
                "backgroundClipboard": false,
                "pasteShortcuts": ["standard", "ctrl-shift-v", "shift-insert"],
                "systemSpeechAssets": false,
            })
        );
    }

    #[test]
    fn command_helper_reports_host_os_and_maps_provider_errors() {
        let permissions = StubPermissions(Ok(PermissionReport::new(vec![
            (PermissionKind::Microphone, PermissionStatus::Granted),
            (PermissionKind::Accessibility, PermissionStatus::Granted),
        ])));
        let globe = StubGlobeGuard;
        let conflicts = StubConflictMonitor;
        let view = capabilities_view(
            &permissions,
            Some(&globe),
            Some(&conflicts),
            Some(PermissionKind::Accessibility),
            ShortcutCapabilities::full(),
            true,
            vec![PasteShortcut::Standard],
            true,
        )
        .unwrap();
        assert_eq!(view.platform, std::env::consts::OS);
        assert!(view.conflict_detection);
        assert!(view.globe_key);
        assert_eq!(
            view.required_permissions,
            vec!["microphone", "accessibility"]
        );
        assert_eq!(view.shortcut_permission, Some("accessibility"));
        assert_eq!(view.shortcuts, ShortcutCapabilities::full());
        assert!(view.background_clipboard);
        assert_eq!(view.paste_shortcuts, vec!["standard"]);
        assert!(view.system_speech_assets);

        let failing = StubPermissions(Err(AppError::internal("cannot query permissions")));
        let problem = capabilities_view(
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
        assert_eq!(
            serde_json::to_value(problem).unwrap(),
            json!({ "reason": "internal", "permission": null })
        );
    }
}
