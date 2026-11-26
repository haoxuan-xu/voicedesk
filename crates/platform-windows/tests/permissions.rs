use std::sync::Mutex;

use dictation_api::PermissionProvider;
use dictation_types::{AppError, AppResult, ErrorKind, PermissionKind, PermissionStatus};
use platform_windows::{
    MICROPHONE_SETTINGS_URI, PermissionBackend, Permissions, check_shell_execute_result,
    map_capability_access_status, settings_uri,
};

struct FakePermissionBackend {
    microphone: Mutex<AppResult<PermissionStatus>>,
    launch_result: Mutex<AppResult<()>>,
    launched_uris: Mutex<Vec<String>>,
}

impl FakePermissionBackend {
    fn new(status: PermissionStatus) -> Self {
        Self {
            microphone: Mutex::new(Ok(status)),
            launch_result: Mutex::new(Ok(())),
            launched_uris: Mutex::new(Vec::new()),
        }
    }

    fn failing_query(err: AppError) -> Self {
        Self {
            microphone: Mutex::new(Err(err)),
            launch_result: Mutex::new(Ok(())),
            launched_uris: Mutex::new(Vec::new()),
        }
    }

    fn failing_launch(err: AppError) -> Self {
        Self {
            microphone: Mutex::new(Ok(PermissionStatus::Denied)),
            launch_result: Mutex::new(Err(err)),
            launched_uris: Mutex::new(Vec::new()),
        }
    }

    fn launched(&self) -> Vec<String> {
        self.launched_uris.lock().unwrap().clone()
    }
}

impl PermissionBackend for FakePermissionBackend {
    fn query_microphone(&self) -> AppResult<PermissionStatus> {
        self.microphone.lock().unwrap().clone()
    }

    fn launch_uri(&self, uri: &str) -> AppResult<()> {
        self.launched_uris.lock().unwrap().push(uri.to_owned());
        self.launch_result.lock().unwrap().clone()
    }
}

#[test]
fn capability_access_status_maps_every_documented_value_and_unknown_to_not_determined() {
    assert_eq!(
        map_capability_access_status(0),
        PermissionStatus::Restricted
    );
    assert_eq!(map_capability_access_status(1), PermissionStatus::Denied);
    assert_eq!(map_capability_access_status(2), PermissionStatus::Denied);
    assert_eq!(
        map_capability_access_status(3),
        PermissionStatus::NotDetermined
    );
    assert_eq!(map_capability_access_status(4), PermissionStatus::Granted);

    for unknown in [-1, 5, 99, i32::MIN, i32::MAX] {
        assert_eq!(
            map_capability_access_status(unknown),
            PermissionStatus::NotDetermined,
            "unknown value {unknown} must not fabricate granted or denied"
        );
    }
}

#[test]
fn settings_uri_is_only_defined_for_microphone() {
    assert_eq!(
        settings_uri(PermissionKind::Microphone),
        Some("ms-settings:privacy-microphone")
    );
    assert_eq!(
        settings_uri(PermissionKind::Microphone),
        Some(MICROPHONE_SETTINGS_URI)
    );
    for other in [
        PermissionKind::Accessibility,
        PermissionKind::InputMonitoring,
        PermissionKind::SystemAudio,
        PermissionKind::PortalGlobalShortcuts,
        PermissionKind::PortalRemoteInput,
    ] {
        assert_eq!(settings_uri(other), None, "{other:?}");
    }
}

#[test]
fn shell_execute_result_requires_strictly_greater_than_32() {
    for failure in [0, 2, 5, 31, 32, -1] {
        let err = check_shell_execute_result(failure).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Internal, "code {failure}");
        assert!(err.message.contains(&failure.to_string()));
    }
    for success in [33, 42, 1024] {
        assert!(
            check_shell_execute_result(success).is_ok(),
            "code {success}"
        );
    }
}

#[test]
fn report_lists_only_microphone_and_reflects_backend_status() {
    for status in [
        PermissionStatus::Granted,
        PermissionStatus::Denied,
        PermissionStatus::NotDetermined,
        PermissionStatus::Restricted,
    ] {
        let provider: Box<dyn PermissionProvider> =
            Box::new(Permissions::new(FakePermissionBackend::new(status)));
        let report = provider.permissions().unwrap();
        assert_eq!(
            report.permissions,
            vec![(PermissionKind::Microphone, status)]
        );
        assert_eq!(report.status_of(PermissionKind::Microphone), status);
        assert_eq!(report.all_granted(), status.is_granted());
        if status.is_granted() {
            assert!(report.missing().is_empty());
        } else {
            assert_eq!(report.missing(), vec![PermissionKind::Microphone]);
        }
    }
}

#[test]
fn microphone_request_is_unsupported_and_never_opens_settings_implicitly() {
    for status in [
        PermissionStatus::Denied,
        PermissionStatus::NotDetermined,
        PermissionStatus::Restricted,
        PermissionStatus::Granted,
    ] {
        let backend = FakePermissionBackend::new(status);
        let provider = Permissions::new(&backend);
        let err = provider.request(PermissionKind::Microphone).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Unsupported, "{status:?}");
        assert!(backend.launched().is_empty(), "{status:?}");
    }
}

#[test]
fn non_windows_permission_kinds_are_rejected_with_validation_error() {
    let backend = FakePermissionBackend::new(PermissionStatus::Granted);
    let provider = Permissions::new(&backend);

    for kind in [
        PermissionKind::Accessibility,
        PermissionKind::InputMonitoring,
        PermissionKind::SystemAudio,
        PermissionKind::PortalGlobalShortcuts,
        PermissionKind::PortalRemoteInput,
    ] {
        let req_err = provider.request(kind).unwrap_err();
        assert_eq!(req_err.kind, ErrorKind::Validation, "request({kind:?})");
        let open_err = provider.open_settings(kind).unwrap_err();
        assert_eq!(
            open_err.kind,
            ErrorKind::Validation,
            "open_settings({kind:?})"
        );
    }
    assert!(backend.launched().is_empty());
}

#[test]
fn open_settings_for_microphone_launches_privacy_microphone_uri() {
    let backend = FakePermissionBackend::new(PermissionStatus::Denied);
    let provider = Permissions::new(&backend);

    provider.open_settings(PermissionKind::Microphone).unwrap();
    assert_eq!(backend.launched(), vec!["ms-settings:privacy-microphone"]);
}

#[test]
fn backend_errors_propagate_without_masking() {
    let query_provider = Permissions::new(FakePermissionBackend::failing_query(
        AppError::internal("query failed"),
    ));
    assert_eq!(
        query_provider.permissions().unwrap_err().kind,
        ErrorKind::Internal
    );

    let launch_provider = Permissions::new(FakePermissionBackend::failing_launch(
        AppError::internal("launch failed"),
    ));
    assert_eq!(
        launch_provider
            .open_settings(PermissionKind::Microphone)
            .unwrap_err()
            .kind,
        ErrorKind::Internal
    );
}

impl PermissionBackend for &FakePermissionBackend {
    fn query_microphone(&self) -> AppResult<PermissionStatus> {
        (*self).query_microphone()
    }

    fn launch_uri(&self, uri: &str) -> AppResult<()> {
        (*self).launch_uri(uri)
    }
}
