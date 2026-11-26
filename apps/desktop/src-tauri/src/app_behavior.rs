//! Startup behavior, launch-at-login registration, Dock activation policy, log folder opening,
//! and feedback links.

use std::error::Error;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use dictation_types::{AppError, AppResult};
use serde_json::Value;
use tauri::{AppHandle, Manager};
use tauri_plugin_autostart::AutoLaunchManager;
use tauri_plugin_store::StoreExt;

use crate::InitialSettings;
use crate::dictation::problem::{Problem, problem};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct AppBehavior {
    pub(crate) start_hidden: bool,
    pub(crate) launch_at_login: bool,
    pub(crate) show_tray_icon: bool,
}

/// Formats an error together with its full `source()` chain for diagnostic logs.
pub(crate) fn format_error_chain(error: &(dyn Error + 'static)) -> String {
    let mut chain = error.to_string();
    let mut current = error.source();
    while let Some(source) = current {
        chain.push_str(": ");
        chain.push_str(&source.to_string());
        current = source.source();
    }
    chain
}

pub(crate) fn resolve_app_behavior(
    saved_dictation: Option<&Value>,
    initial: &InitialSettings,
) -> AppBehavior {
    let bool_field = |key: &str, default: bool| {
        saved_dictation
            .and_then(|value| value.get(key))
            .and_then(Value::as_bool)
            .unwrap_or(default)
    };
    AppBehavior {
        start_hidden: bool_field("startHidden", initial.start_hidden),
        launch_at_login: bool_field("launchAtLogin", initial.launch_at_login),
        show_tray_icon: bool_field("showTrayIcon", initial.show_tray_icon),
    }
}

pub(crate) fn read_saved_app_behavior(app: &AppHandle) -> AppBehavior {
    let initial = crate::app_config().initial_settings;
    let saved = app
        .store(crate::SETTINGS)
        .ok()
        .and_then(|store| store.get("dictation"));
    resolve_app_behavior(saved.as_ref(), &initial)
}

pub(crate) fn should_start_hidden_now(app: &AppHandle) -> bool {
    read_saved_app_behavior(app).start_hidden
}

/// Tells the frontend startup flow whether the main window should stay hidden on launch.
#[tauri::command]
pub(crate) fn should_start_hidden(app: AppHandle) -> bool {
    should_start_hidden_now(&app)
}

#[cfg(any(target_os = "macos", test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DockPolicy {
    Regular,
    Accessory,
}

#[cfg(target_os = "macos")]
impl DockPolicy {
    fn to_tauri(self) -> tauri::ActivationPolicy {
        match self {
            Self::Regular => tauri::ActivationPolicy::Regular,
            Self::Accessory => tauri::ActivationPolicy::Accessory,
        }
    }
}

/// Shows the Dock icon only while the main window is visible; closing it to the background or
/// starting hidden switches to `Accessory` regardless of whether the tray icon is enabled.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn dock_policy_for(main_window_visible: bool) -> DockPolicy {
    if main_window_visible {
        DockPolicy::Regular
    } else {
        DockPolicy::Accessory
    }
}

#[cfg(any(target_os = "macos", test))]
pub(crate) fn startup_dock_policy(behavior: AppBehavior) -> DockPolicy {
    dock_policy_for(!behavior.start_hidden)
}

struct MainWindowVisibility(AtomicBool);

/// Configures the initial macOS activation policy before the event loop starts and records
/// whether the main window is expected to be visible.
pub(crate) fn setup_dock_policy(
    #[cfg_attr(not(target_os = "macos"), allow(unused_mut))] mut app: tauri::App,
) -> tauri::App {
    let behavior = read_saved_app_behavior(app.handle());
    let visible = !behavior.start_hidden;
    #[cfg(target_os = "macos")]
    app.set_activation_policy(startup_dock_policy(behavior).to_tauri());
    app.manage(MainWindowVisibility(AtomicBool::new(visible)));
    app
}

pub(crate) fn is_main_window_expected_visible(app: &AppHandle) -> bool {
    app.state::<MainWindowVisibility>()
        .0
        .load(Ordering::Acquire)
}

pub(crate) fn set_main_window_visible(app: &AppHandle, visible: bool) {
    app.state::<MainWindowVisibility>()
        .0
        .store(visible, Ordering::Release);
    #[cfg(target_os = "macos")]
    if let Err(error) = app.set_activation_policy(dock_policy_for(visible).to_tauri()) {
        log::error!(
            target: "voicedeck::app_behavior",
            "could not update activation policy for main window visibility ({visible}): {}",
            format_error_chain(&error)
        );
    }
}

pub(crate) fn reveal_main_window(app: &AppHandle, window: &tauri::WebviewWindow) {
    set_main_window_visible(app, true);
    #[cfg(target_os = "macos")]
    if let Err(error) = app.show() {
        log::warn!(
            target: "voicedeck::window",
            "could not unhide application: {}",
            format_error_chain(&error)
        );
    }
    if let Err(error) = window
        .unminimize()
        .and_then(|()| window.show())
        .and_then(|()| window.set_focus())
    {
        log::error!(
            target: "voicedeck::window",
            "could not show the main window: {}",
            format_error_chain(&error)
        );
    }
}

/// Shows and focuses the main window through the backend's unified activation path.
#[tauri::command]
pub(crate) fn show_main_window(app: AppHandle) {
    crate::show_main_window(&app);
}

pub(crate) trait AutostartBackend {
    fn is_enabled(&self) -> Result<bool, String>;
    fn enable(&self) -> Result<(), String>;
    fn disable(&self) -> Result<(), String>;
}

struct TauriAutostart<'a>(&'a AutoLaunchManager);

impl AutostartBackend for TauriAutostart<'_> {
    fn is_enabled(&self) -> Result<bool, String> {
        self.0.is_enabled().map_err(|err| format_error_chain(&err))
    }

    fn enable(&self) -> Result<(), String> {
        self.0.enable().map_err(|err| format_error_chain(&err))
    }

    fn disable(&self) -> Result<(), String> {
        self.0.disable().map_err(|err| format_error_chain(&err))
    }
}

/// Synchronizes the OS launch-at-login registration with `desired`.
///
/// When `explicit_change` is false (saving unrelated settings) and querying the OS status fails,
/// the failure is logged without blocking unrelated settings saves.
pub(crate) fn sync_launch_at_login_with(
    backend: &dyn AutostartBackend,
    desired: bool,
    explicit_change: bool,
) -> AppResult<()> {
    match backend.is_enabled() {
        Ok(current) if current == desired => return Ok(()),
        Ok(_) => {}
        Err(chain) if !explicit_change => {
            log::warn!(
                target: "voicedeck::app_behavior",
                "could not query launch-at-login state while saving other settings: {chain}"
            );
            return Ok(());
        }
        Err(chain) => {
            log::warn!(
                target: "voicedeck::app_behavior",
                "could not query launch-at-login state before updating to {desired}: {chain}"
            );
        }
    }
    let result = if desired {
        backend.enable()
    } else {
        backend.disable()
    };
    result.map_err(|chain| {
        let action = if desired { "enable" } else { "disable" };
        log::error!(
            target: "voicedeck::app_behavior",
            "failed to {action} launch-at-login: {chain}"
        );
        AppError::internal(format!("could not {action} launch at login: {chain}"))
    })
}

pub(crate) fn reconcile_launch_at_login_with(
    backend: &dyn AutostartBackend,
    saved: Option<bool>,
    default_value: bool,
) -> bool {
    match backend.is_enabled() {
        Ok(enabled) => enabled,
        Err(chain) => {
            log::warn!(
                target: "voicedeck::app_behavior",
                "could not read OS launch-at-login state; falling back to saved value: {chain}"
            );
            saved.unwrap_or(default_value)
        }
    }
}

pub(crate) fn sync_launch_at_login(
    app: &AppHandle,
    desired: bool,
    explicit_change: bool,
) -> AppResult<()> {
    let Some(manager) = app.try_state::<AutoLaunchManager>() else {
        log::warn!(
            target: "voicedeck::app_behavior",
            "autostart plugin state is unavailable; skipping launch-at-login sync"
        );
        return Ok(());
    };
    sync_launch_at_login_with(&TauriAutostart(&manager), desired, explicit_change)
}

pub(crate) fn reconcile_launch_at_login(
    app: &AppHandle,
    saved: Option<bool>,
    default_value: bool,
) -> bool {
    let Some(manager) = app.try_state::<AutoLaunchManager>() else {
        return saved.unwrap_or(default_value);
    };
    reconcile_launch_at_login_with(&TauriAutostart(&manager), saved, default_value)
}

pub(crate) fn ensure_and_open_logs_dir(
    dir: &Path,
    open: impl FnOnce(&Path) -> AppResult<()>,
) -> AppResult<()> {
    if let Err(error) = fs::create_dir_all(dir) {
        let chain = format_error_chain(&error);
        log::error!(
            target: "voicedeck::app_behavior",
            "failed to create logs directory: {chain}"
        );
        return Err(AppError::storage(format!(
            "could not create logs folder: {chain}"
        )));
    }
    open(dir)
}

pub(crate) fn open_logs_folder_for(app: &AppHandle) -> AppResult<()> {
    let dir = app.path().app_log_dir().map_err(|error| {
        let chain = format_error_chain(&error);
        log::error!(
            target: "voicedeck::app_behavior",
            "failed to resolve logs directory: {chain}"
        );
        AppError::storage(format!("could not resolve logs folder: {chain}"))
    })?;
    ensure_and_open_logs_dir(&dir, |path| {
        tauri_plugin_opener::open_path(path, None::<&str>).map_err(|error| {
            let chain = format_error_chain(&error);
            log::error!(
                target: "voicedeck::app_behavior",
                "failed to open logs directory: {chain}"
            );
            AppError::internal(format!("could not open logs folder: {chain}"))
        })
    })
}

/// Opens the platform log directory in the system file manager, creating it if needed.
#[tauri::command]
pub(crate) fn open_logs_folder(app: AppHandle) -> Result<(), Problem> {
    open_logs_folder_for(&app).map_err(problem)
}

#[cfg(test)]
#[path = "app_behavior_tests.rs"]
mod tests;
