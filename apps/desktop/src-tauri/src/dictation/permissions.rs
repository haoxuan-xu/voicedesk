//! The commands that read, ask for and open the settings of the permissions dictation needs.

use super::*;

#[tauri::command]
pub(crate) fn permissions(app: AppHandle) -> Result<Vec<PermissionView>, Problem> {
    let report = state(&app)?
        .permissions
        .permissions()
        .inspect_err(|err| {
            log::error!(
                target: "voicedeck::permissions",
                "Permission check failed (kind={}): {err}",
                err.kind.code()
            );
        })
        .map_err(problem)?;
    Ok(views::permission_views(&report))
}

const ALL_PERMISSION_KINDS: &[PermissionKind] = &[
    PermissionKind::Microphone,
    PermissionKind::Accessibility,
    PermissionKind::InputMonitoring,
    PermissionKind::SystemAudio,
    PermissionKind::PortalGlobalShortcuts,
    PermissionKind::PortalRemoteInput,
];

fn permission_kind(name: &str) -> Result<PermissionKind, Problem> {
    ALL_PERMISSION_KINDS
        .iter()
        .copied()
        .find(|kind| views::permission_name(*kind) == name)
        .ok_or_else(|| problem(AppError::validation(format!("unknown permission '{name}'"))))
}

fn should_request_directly(kind: PermissionKind, status: PermissionStatus) -> bool {
    status == PermissionStatus::NotDetermined
        || matches!(
            kind,
            PermissionKind::Accessibility
                | PermissionKind::PortalGlobalShortcuts
                | PermissionKind::PortalRemoteInput
        )
}

/// Asks the system where it still asks and opens its settings where it no longer does or has no
/// prompt API. The microphone is asked about once; asking for Accessibility also puts the app in
/// its list in the settings, and desktop-portal permissions re-prompt through the portal, so
/// those are asked for every time.
fn request_or_open(provider: &dyn PermissionProvider, kind: PermissionKind) -> AppResult<()> {
    let status = provider.permissions()?.status_of(kind);
    if should_request_directly(kind, status) {
        match provider.request(kind) {
            Err(error) if error.kind == ErrorKind::Unsupported => provider.open_settings(kind),
            result => result,
        }
    } else {
        provider.open_settings(kind)
    }
}

/// Opening the settings waits, so this runs off the main thread.
#[tauri::command]
pub(crate) async fn request_permission(app: AppHandle, kind: String) -> Result<(), Problem> {
    let kind = permission_kind(&kind)?;
    let provider = Arc::clone(&state(&app)?.permissions);
    tauri::async_runtime::spawn_blocking(move || {
        request_or_open(&*provider, kind).inspect_err(|err| {
            log::error!(
                target: "voicedeck::permissions",
                "Requesting permission '{kind}' failed (kind={}): {err}",
                err.kind.code()
            );
        })
    })
    .await
    .map_err(internal)?
    .map_err(problem)
}

/// Waits for the system to open the settings, so it runs off the main thread. Platforms without a
/// portable settings page return `Unsupported` from their `PermissionProvider`.
#[tauri::command]
pub(crate) async fn open_permission_settings(app: AppHandle, kind: String) -> Result<(), Problem> {
    let kind = permission_kind(&kind)?;
    let provider = Arc::clone(&state(&app)?.permissions);
    tauri::async_runtime::spawn_blocking(move || {
        provider.open_settings(kind).inspect_err(|err| {
            log::error!(
                target: "voicedeck::permissions",
                "Opening settings for permission '{kind}' failed (kind={}): {err}",
                err.kind.code()
            );
        })
    })
    .await
    .map_err(internal)?
    .map_err(problem)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use dictation_types::PermissionReport;

    use super::*;

    #[derive(Debug, Clone, PartialEq, Eq)]
    enum Call {
        Request(PermissionKind),
        OpenSettings(PermissionKind),
    }

    struct StubPermissions {
        report: PermissionReport,
        request_result: AppResult<()>,
        open_result: AppResult<()>,
        calls: Mutex<Vec<Call>>,
    }

    impl StubPermissions {
        fn new(
            entries: Vec<(PermissionKind, PermissionStatus)>,
            request_result: AppResult<()>,
        ) -> Self {
            Self {
                report: PermissionReport::new(entries),
                request_result,
                open_result: Ok(()),
                calls: Mutex::new(Vec::new()),
            }
        }

        fn with_open_result(mut self, open_result: AppResult<()>) -> Self {
            self.open_result = open_result;
            self
        }

        fn calls(&self) -> Vec<Call> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl PermissionProvider for StubPermissions {
        fn permissions(&self) -> AppResult<PermissionReport> {
            Ok(self.report.clone())
        }

        fn request(&self, kind: PermissionKind) -> AppResult<()> {
            self.calls.lock().unwrap().push(Call::Request(kind));
            self.request_result.clone()
        }

        fn open_settings(&self, kind: PermissionKind) -> AppResult<()> {
            self.calls.lock().unwrap().push(Call::OpenSettings(kind));
            self.open_result.clone()
        }
    }

    #[test]
    fn permission_kind_round_trips_every_variant_and_rejects_unknown_names() {
        for &kind in ALL_PERMISSION_KINDS {
            match kind {
                PermissionKind::Microphone
                | PermissionKind::Accessibility
                | PermissionKind::InputMonitoring
                | PermissionKind::SystemAudio
                | PermissionKind::PortalGlobalShortcuts
                | PermissionKind::PortalRemoteInput => {}
            }
            let name = views::permission_name(kind);
            assert_eq!(permission_kind(name).unwrap(), kind);
        }
        assert_eq!(
            permission_kind("portalGlobalShortcuts").unwrap(),
            PermissionKind::PortalGlobalShortcuts
        );
        assert_eq!(
            permission_kind("portalRemoteInput").unwrap(),
            PermissionKind::PortalRemoteInput
        );
        let err = permission_kind("portal-global-shortcuts").unwrap_err();
        assert_eq!(
            serde_json::to_value(err).unwrap()["reason"],
            serde_json::json!("validation")
        );
    }

    #[test]
    fn unasked_permission_requests_without_opening_settings_when_supported() {
        let provider = StubPermissions::new(
            vec![(PermissionKind::Microphone, PermissionStatus::NotDetermined)],
            Ok(()),
        );
        request_or_open(&provider, PermissionKind::Microphone).unwrap();
        assert_eq!(
            provider.calls(),
            vec![Call::Request(PermissionKind::Microphone)]
        );
    }

    #[test]
    fn unasked_permission_falls_back_to_settings_when_request_is_unsupported() {
        let provider = StubPermissions::new(
            vec![(PermissionKind::Microphone, PermissionStatus::NotDetermined)],
            Err(AppError::unsupported("no system prompt")),
        );
        request_or_open(&provider, PermissionKind::Microphone).unwrap();
        assert_eq!(
            provider.calls(),
            vec![
                Call::Request(PermissionKind::Microphone),
                Call::OpenSettings(PermissionKind::Microphone),
            ]
        );
    }

    #[test]
    fn non_unsupported_request_errors_do_not_fall_back_to_settings() {
        let provider = StubPermissions::new(
            vec![(PermissionKind::Microphone, PermissionStatus::Granted)],
            Err(AppError::validation("not needed on this OS")),
        );
        let error = request_or_open(&provider, PermissionKind::Accessibility).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Validation);
        assert_eq!(
            provider.calls(),
            vec![Call::Request(PermissionKind::Accessibility)]
        );
    }

    #[test]
    fn denied_microphone_opens_settings_directly() {
        let provider = StubPermissions::new(
            vec![(PermissionKind::Microphone, PermissionStatus::Denied)],
            Ok(()),
        );
        request_or_open(&provider, PermissionKind::Microphone).unwrap();
        assert_eq!(
            provider.calls(),
            vec![Call::OpenSettings(PermissionKind::Microphone)]
        );

        let unsupported_provider = StubPermissions::new(
            vec![(PermissionKind::Microphone, PermissionStatus::Denied)],
            Ok(()),
        )
        .with_open_result(Err(AppError::unsupported("settings page unavailable")));
        let error = request_or_open(&unsupported_provider, PermissionKind::Microphone).unwrap_err();
        assert_eq!(error.kind, ErrorKind::Unsupported);
    }

    #[test]
    fn denied_accessibility_and_portal_permissions_still_request_first() {
        let provider = StubPermissions::new(
            vec![
                (PermissionKind::Accessibility, PermissionStatus::Denied),
                (
                    PermissionKind::PortalGlobalShortcuts,
                    PermissionStatus::Denied,
                ),
                (PermissionKind::PortalRemoteInput, PermissionStatus::Denied),
            ],
            Ok(()),
        );
        for kind in [
            PermissionKind::Accessibility,
            PermissionKind::PortalGlobalShortcuts,
            PermissionKind::PortalRemoteInput,
        ] {
            request_or_open(&provider, kind).unwrap();
        }
        assert_eq!(
            provider.calls(),
            vec![
                Call::Request(PermissionKind::Accessibility),
                Call::Request(PermissionKind::PortalGlobalShortcuts),
                Call::Request(PermissionKind::PortalRemoteInput),
            ]
        );
    }
}
