use std::cell::RefCell;
use std::env;
use std::error::Error;
use std::fmt;
use std::fs;
use std::path::PathBuf;

use dictation_types::{AppError, ErrorKind};
use serde_json::json;

use super::*;

#[derive(Debug)]
struct InnerError(&'static str);

impl fmt::Display for InnerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl Error for InnerError {}

#[derive(Debug)]
struct OuterError {
    message: &'static str,
    source: InnerError,
}

impl fmt::Display for OuterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message)
    }
}

impl Error for OuterError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(&self.source)
    }
}

struct FakeAutostart {
    enabled: RefCell<Result<bool, String>>,
    enable_err: Option<String>,
    disable_err: Option<String>,
    calls: RefCell<Vec<&'static str>>,
}

impl FakeAutostart {
    fn new(enabled: bool) -> Self {
        Self {
            enabled: RefCell::new(Ok(enabled)),
            enable_err: None,
            disable_err: None,
            calls: RefCell::new(Vec::new()),
        }
    }

    fn calls(&self) -> Vec<&'static str> {
        self.calls.borrow().clone()
    }
}

impl AutostartBackend for FakeAutostart {
    fn is_enabled(&self) -> Result<bool, String> {
        self.calls.borrow_mut().push("is_enabled");
        self.enabled.borrow().clone()
    }

    fn enable(&self) -> Result<(), String> {
        self.calls.borrow_mut().push("enable");
        if let Some(err) = &self.enable_err {
            return Err(err.clone());
        }
        *self.enabled.borrow_mut() = Ok(true);
        Ok(())
    }

    fn disable(&self) -> Result<(), String> {
        self.calls.borrow_mut().push("disable");
        if let Some(err) = &self.disable_err {
            return Err(err.clone());
        }
        *self.enabled.borrow_mut() = Ok(false);
        Ok(())
    }
}

#[test]
fn format_error_chain_includes_nested_sources() {
    let err = OuterError {
        message: "outer failure",
        source: InnerError("root cause"),
    };
    assert_eq!(format_error_chain(&err), "outer failure: root cause");
}

#[test]
fn resolve_app_behavior_defaults_when_missing_and_reads_saved_booleans() {
    let initial = crate::app_config().initial_settings;

    let defaults = resolve_app_behavior(None, &initial);
    assert_eq!(
        defaults,
        AppBehavior {
            start_hidden: false,
            launch_at_login: false,
            show_tray_icon: true,
        }
    );

    let legacy = json!({ "languages": ["en"] });
    assert_eq!(resolve_app_behavior(Some(&legacy), &initial), defaults);

    let configured = json!({
        "startHidden": true,
        "launchAtLogin": true,
        "showTrayIcon": false
    });
    assert_eq!(
        resolve_app_behavior(Some(&configured), &initial),
        AppBehavior {
            start_hidden: true,
            launch_at_login: true,
            show_tray_icon: false,
        }
    );
}

#[test]
fn sync_launch_at_login_is_idempotent_toggles_and_propagates_failures() {
    let backend = FakeAutostart::new(false);
    sync_launch_at_login_with(&backend, false, false).unwrap();
    assert_eq!(backend.calls(), vec!["is_enabled"]);

    sync_launch_at_login_with(&backend, true, true).unwrap();
    assert_eq!(backend.calls(), vec!["is_enabled", "is_enabled", "enable"]);

    sync_launch_at_login_with(&backend, true, false).unwrap();
    assert_eq!(
        backend.calls(),
        vec!["is_enabled", "is_enabled", "enable", "is_enabled"]
    );

    sync_launch_at_login_with(&backend, false, true).unwrap();
    assert_eq!(
        backend.calls(),
        vec![
            "is_enabled",
            "is_enabled",
            "enable",
            "is_enabled",
            "is_enabled",
            "disable"
        ]
    );

    let mut failing = FakeAutostart::new(false);
    failing.enable_err = Some("permission denied".to_owned());
    let err = sync_launch_at_login_with(&failing, true, true).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Internal);
    assert!(err.message.contains("permission denied"));

    let unreadable = FakeAutostart {
        enabled: RefCell::new(Err("registry unavailable".to_owned())),
        enable_err: Some("would fail".to_owned()),
        disable_err: None,
        calls: RefCell::new(Vec::new()),
    };
    sync_launch_at_login_with(&unreadable, true, false).unwrap();
    assert_eq!(unreadable.calls(), vec!["is_enabled"]);

    let err = sync_launch_at_login_with(&unreadable, true, true).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Internal);
    assert_eq!(
        unreadable.calls(),
        vec!["is_enabled", "is_enabled", "enable"]
    );
}

#[test]
fn reconcile_launch_at_login_prefers_os_state_and_falls_back_on_error() {
    let enabled = FakeAutostart::new(true);
    assert!(reconcile_launch_at_login_with(&enabled, Some(false), false));

    let disabled = FakeAutostart::new(false);
    assert!(!reconcile_launch_at_login_with(&disabled, Some(true), true));

    let unreadable = FakeAutostart {
        enabled: RefCell::new(Err("unavailable".to_owned())),
        enable_err: None,
        disable_err: None,
        calls: RefCell::new(Vec::new()),
    };
    assert!(reconcile_launch_at_login_with(
        &unreadable,
        Some(true),
        false
    ));
    assert!(!reconcile_launch_at_login_with(&unreadable, None, false));
}

#[test]
fn ensure_and_open_logs_dir_creates_missing_directory_and_propagates_opener_errors() {
    let dir = env::temp_dir().join(format!(
        "voicedeck-app-behavior-logs-test-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    assert!(!dir.exists());

    let mut opened: Option<PathBuf> = None;
    ensure_and_open_logs_dir(&dir, |path| {
        opened = Some(path.to_path_buf());
        Ok(())
    })
    .unwrap();
    assert!(dir.is_dir());
    assert_eq!(opened.as_deref(), Some(dir.as_path()));

    let err =
        ensure_and_open_logs_dir(&dir, |_| Err(AppError::internal("opener failed"))).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Internal);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn dock_policy_hides_dock_whenever_main_window_is_hidden_regardless_of_tray() {
    assert_eq!(dock_policy_for(true), DockPolicy::Regular);
    assert_eq!(dock_policy_for(false), DockPolicy::Accessory);

    for show_tray_icon in [true, false] {
        assert_eq!(
            startup_dock_policy(AppBehavior {
                start_hidden: false,
                launch_at_login: false,
                show_tray_icon,
            }),
            DockPolicy::Regular
        );
        assert_eq!(
            startup_dock_policy(AppBehavior {
                start_hidden: true,
                launch_at_login: false,
                show_tray_icon,
            }),
            DockPolicy::Accessory
        );
    }
}
