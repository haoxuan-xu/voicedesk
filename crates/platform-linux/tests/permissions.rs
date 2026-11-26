use dictation_api::PermissionProvider;
use dictation_types::{ErrorKind, PermissionKind, PermissionStatus};
use platform_linux::{DisplayServer, LinuxPermissions};

const ALL_KINDS: &[PermissionKind] = &[
    PermissionKind::Microphone,
    PermissionKind::Accessibility,
    PermissionKind::InputMonitoring,
    PermissionKind::SystemAudio,
    PermissionKind::PortalGlobalShortcuts,
    PermissionKind::PortalRemoteInput,
];

const UNUSED_LINUX_KINDS: &[PermissionKind] = &[
    PermissionKind::Accessibility,
    PermissionKind::InputMonitoring,
    PermissionKind::SystemAudio,
];

const PORTAL_KINDS: &[PermissionKind] = &[
    PermissionKind::PortalGlobalShortcuts,
    PermissionKind::PortalRemoteInput,
];

#[test]
fn report_is_empty_without_fabricating_status_for_every_display_server() {
    for &kind in ALL_KINDS {
        match kind {
            PermissionKind::Microphone
            | PermissionKind::Accessibility
            | PermissionKind::InputMonitoring
            | PermissionKind::SystemAudio
            | PermissionKind::PortalGlobalShortcuts
            | PermissionKind::PortalRemoteInput => {}
        }
    }
    for server in [
        DisplayServer::X11,
        DisplayServer::Wayland,
        DisplayServer::Unknown,
    ] {
        let provider = LinuxPermissions::for_display_server(server);
        let report = provider.permissions().unwrap();
        assert!(report.permissions.is_empty(), "server={server:?}");
        assert!(report.all_granted(), "server={server:?}");
        assert!(report.missing().is_empty(), "server={server:?}");
        for &kind in ALL_KINDS {
            assert_eq!(
                report.status_of(kind),
                PermissionStatus::NotDetermined,
                "server={server:?}, kind={kind}"
            );
        }
    }
}

#[test]
fn microphone_request_and_settings_report_unsupported_across_sessions() {
    for server in [
        DisplayServer::X11,
        DisplayServer::Wayland,
        DisplayServer::Unknown,
    ] {
        let provider = LinuxPermissions::for_display_server(server);
        assert_eq!(
            provider
                .request(PermissionKind::Microphone)
                .unwrap_err()
                .kind,
            ErrorKind::Unsupported,
            "server={server:?}"
        );
        assert_eq!(
            provider
                .open_settings(PermissionKind::Microphone)
                .unwrap_err()
                .kind,
            ErrorKind::Unsupported,
            "server={server:?}"
        );
    }
}

#[test]
fn nonexistent_linux_permissions_return_validation_error_across_sessions() {
    for server in [
        DisplayServer::X11,
        DisplayServer::Wayland,
        DisplayServer::Unknown,
    ] {
        let provider = LinuxPermissions::for_display_server(server);
        for &kind in UNUSED_LINUX_KINDS {
            assert_eq!(
                provider.request(kind).unwrap_err().kind,
                ErrorKind::Validation,
                "server={server:?}, kind={kind}"
            );
            assert_eq!(
                provider.open_settings(kind).unwrap_err().kind,
                ErrorKind::Validation,
                "server={server:?}, kind={kind}"
            );
        }
    }
}

#[test]
fn portal_permissions_are_validation_on_x11_and_unsupported_on_wayland_or_unknown() {
    let x11 = LinuxPermissions::for_display_server(DisplayServer::X11);
    for &kind in PORTAL_KINDS {
        assert_eq!(
            x11.request(kind).unwrap_err().kind,
            ErrorKind::Validation,
            "x11 request {kind}"
        );
        assert_eq!(
            x11.open_settings(kind).unwrap_err().kind,
            ErrorKind::Validation,
            "x11 open_settings {kind}"
        );
    }

    for server in [DisplayServer::Wayland, DisplayServer::Unknown] {
        let provider = LinuxPermissions::for_display_server(server);
        for &kind in PORTAL_KINDS {
            assert_eq!(
                provider.request(kind).unwrap_err().kind,
                ErrorKind::Unsupported,
                "{server:?} request {kind}"
            );
            assert_eq!(
                provider.open_settings(kind).unwrap_err().kind,
                ErrorKind::Unsupported,
                "{server:?} open_settings {kind}"
            );
        }
    }
}

#[test]
fn default_provider_is_usable_as_trait_object() {
    let provider: Box<dyn PermissionProvider> = Box::new(LinuxPermissions::new());
    let report = provider.permissions().unwrap();
    assert!(report.permissions.is_empty());
    assert!(report.all_granted());
    assert_eq!(
        provider
            .request(PermissionKind::Accessibility)
            .unwrap_err()
            .kind,
        ErrorKind::Validation
    );
    assert_eq!(
        provider
            .request(PermissionKind::Microphone)
            .unwrap_err()
            .kind,
        ErrorKind::Unsupported
    );
}
