mod active_monitor;
mod app_behavior;
mod ask_card;
mod capsule;
mod dictation;
mod i18n;
mod logging;
mod menu;
mod system_language;
mod system_notification;
mod tray;
mod tray_menu;

use std::sync::atomic::{AtomicBool, Ordering};

use serde::Deserialize;

const SETTINGS: &str = "settings.json";
/// The label of the window the configuration declares without one.
const MAIN_WINDOW: &str = "main";
/// Overlay windows manage their own geometry per session and are excluded from window-state.
const WINDOW_STATE_DENYLIST: &[&str] = &[capsule::LABEL, ask_card::LABEL];

/// Whether a non-capsule window of this application currently holds keyboard focus.
static MAIN_WINDOW_FOCUSED: AtomicBool = AtomicBool::new(false);
/// Whether an editable text control inside this application's window currently holds focus.
static EDITABLE_FOCUSED: AtomicBool = AtomicBool::new(false);

#[cfg(any(target_os = "linux", test))]
pub(crate) fn is_main_window_focused() -> bool {
    MAIN_WINDOW_FOCUSED.load(Ordering::Acquire)
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux", test))]
pub(crate) fn is_editable_focused() -> bool {
    EDITABLE_FOCUSED.load(Ordering::Acquire)
}

fn note_window_focus(label: &str, focused: bool) {
    if label == MAIN_WINDOW {
        MAIN_WINDOW_FOCUSED.store(focused, Ordering::Release);
        if !focused {
            EDITABLE_FOCUSED.store(false, Ordering::Release);
        }
    }
}

#[tauri::command]
fn set_editable_focused(focused: bool) {
    EDITABLE_FOCUSED.store(focused, Ordering::Release);
}

fn product<T: serde::de::DeserializeOwned>(section: &str) -> T {
    let file: serde_json::Value =
        serde_json::from_str(include_str!("../../../../product.conf.json"))
            .expect("product.conf.json is not valid JSON");
    serde_json::from_value(file[section].clone()).unwrap_or_else(|error| {
        panic!("product.conf.json has no valid \"{section}\" section: {error}")
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AppConfig {
    show_window_after_seconds: u64,
    initial_settings: InitialSettings,
    capsule: CapsuleConfig,
    ask_card: AskCardConfig,
    dictionary: DictionaryConfig,
    logging: logging::LoggingConfig,
    llm_presets: Vec<LlmPresetConfig>,
    /// How often the page hears how a model download goes.
    download_progress_interval_ms: u64,
    /// How long after an application starts it is looked at for whether it watches keys: a
    /// program sets up such watching a moment after it starts.
    shortcut_check_after_launch_ms: u64,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LlmPresetConfig {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) endpoint: String,
    pub(crate) recommended_model: String,
    #[serde(default)]
    pub(crate) max_context_tokens: Option<u32>,
    #[serde(default)]
    pub(crate) reasoning_effort: Option<String>,
    #[serde(default)]
    pub(crate) legacy_model_id: Option<String>,
    #[serde(default)]
    pub(crate) legacy_secret_key: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DictionaryConfig {
    pub(crate) max_import_bytes: u64,
    pub(crate) max_preview_errors: usize,
}

/// The window that shows dictation is under way.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CapsuleConfig {
    width: f64,
    height: f64,
    /// Between the capsule and the bottom of the screen's usable area.
    bottom_offset: f64,
    /// Between the capsule and the top of the screen's usable area (below the menu bar / notch).
    top_offset: f64,
    /// How often the capsule hears the input level.
    level_interval_ms: u64,
}

/// The floating card that shows Ask anything answers without stealing focus or inserting text.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AskCardConfig {
    /// Fixed card width in logical pixels: readable for paragraphs while staying compact.
    width: f64,
    /// Initial and minimum height in logical pixels for the thinking state.
    min_height: f64,
    /// Maximum height in logical pixels before the answer body scrolls internally.
    max_height: f64,
    /// Gap between the card's bottom edge and the usable screen bottom, matching the capsule.
    bottom_offset: f64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct InitialSettings {
    pub(crate) start_hidden: bool,
    pub(crate) launch_at_login: bool,
    pub(crate) show_tray_icon: bool,
    pub(crate) remove_fillers: bool,
    /// Whether the capsule says when another application watches keys, until the user decides.
    pub(crate) shortcut_shared_notice: bool,
    /// Whether the floating recording capsule is displayed while listening or processing.
    pub(crate) show_overlay: bool,
    /// Screen edge where the floating capsule appears (`bottom` or `top`).
    pub(crate) overlay_position: String,
    pub(crate) correction_enabled: bool,
    pub(crate) correction_prompt: String,
    pub(crate) correction_dictionary_template: String,
    #[cfg(test)]
    pub(crate) translation_prompt: String,
    pub(crate) translation_dictionary_template: String,
    #[cfg(test)]
    pub(crate) ask_prompt: String,
    pub(crate) ask_dictionary_template: String,
    pub(crate) llm_model: Option<String>,
    pub(crate) learning_enabled: bool,
}

fn app_config() -> AppConfig {
    product("app")
}

#[tauri::command]
#[cfg_attr(not(target_os = "macos"), allow(unused_variables))]
fn set_language(app: tauri::AppHandle, language: String, follows_system: bool) {
    #[cfg(target_os = "macos")]
    system_language::set_preferred((!follows_system).then_some(language.as_str()));
    if i18n::set(&language) {
        if let Err(error) = menu::rebuild(&app) {
            log::error!(
                target: "voicedeck::menu",
                "could not rebuild the menu: {}",
                app_behavior::format_error_chain(&error)
            );
        }
        if let Err(error) = tray::rebuild(&app) {
            log::error!(
                target: "voicedeck::tray",
                "could not rebuild the tray menu: {}",
                app_behavior::format_error_chain(&error)
            );
        }
        dictation::reapply_saved(&app);
    }
}

#[tauri::command]
fn restore_defaults(app: tauri::AppHandle, window: tauri::WebviewWindow) -> tauri::Result<()> {
    let Some(config) = app
        .config()
        .app
        .windows
        .iter()
        .find(|config| config.label == window.label())
    else {
        return Ok(());
    };
    window.set_fullscreen(false)?;
    window.unmaximize()?;
    window.set_size(tauri::LogicalSize::new(config.width, config.height))?;
    window.center()
}

#[tauri::command]
fn uses_12_hour_clock() -> Option<bool> {
    system_language::uses_12_hour_clock()
}

#[tauri::command]
fn get_system_language() -> &'static str {
    i18n::system()
}

fn show_window_later(app: tauri::AppHandle) {
    if app_behavior::should_start_hidden_now(&app) {
        return;
    }
    let wait = std::time::Duration::from_secs(app_config().show_window_after_seconds);
    std::thread::spawn(move || {
        std::thread::sleep(wait);
        if app_behavior::should_start_hidden_now(&app)
            || !app_behavior::is_main_window_expected_visible(&app)
        {
            return;
        }
        let Some(window) = tauri::Manager::get_webview_window(&app, MAIN_WINDOW) else {
            return;
        };
        if !window.is_visible().unwrap_or(true) {
            show_main_window(&app);
        }
    });
}

pub(crate) fn show_main_window(app: &tauri::AppHandle) {
    let Some(window) = tauri::Manager::get_webview_window(app, MAIN_WINDOW) else {
        return;
    };
    app_behavior::reveal_main_window(app, &window);
}

fn on_event(app: &tauri::AppHandle, event: tauri::RunEvent) {
    match event {
        tauri::RunEvent::Exit => {
            dictation::release_globe(app);
            dictation::sound::restore_system_audio(app);
        }
        tauri::RunEvent::WindowEvent {
            label,
            event: tauri::WindowEvent::Focused(focused),
            ..
        } => {
            note_window_focus(&label, focused);
            if label == MAIN_WINDOW && !focused {
                dictation::stop_shortcut_recording_if_active(app);
            }
        }
        tauri::RunEvent::WindowEvent {
            label,
            event: tauri::WindowEvent::CloseRequested { api, .. },
            ..
        } if label == MAIN_WINDOW => {
            api.prevent_close();
            note_window_focus(&label, false);
            dictation::stop_shortcut_recording_if_active(app);
            if let Some(window) = tauri::Manager::get_webview_window(app, MAIN_WINDOW) {
                match window.hide() {
                    Ok(()) => app_behavior::set_main_window_visible(app, false),
                    Err(error) => log::warn!("Could not hide the window: {error}"),
                }
            }
        }
        tauri::RunEvent::WindowEvent {
            label,
            event: tauri::WindowEvent::CloseRequested { api, .. },
            ..
        } if label == capsule::LABEL => {
            api.prevent_close();
            capsule::hide(app);
        }
        #[cfg(target_os = "macos")]
        tauri::RunEvent::Reopen { .. } => show_main_window(app),
        _ => {}
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let logging_config = app_config().logging;
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            show_main_window(app);
        }))
        .plugin(logging::build_plugin(&logging_config))
        .plugin(
            tauri_plugin_window_state::Builder::new()
                .with_denylist(WINDOW_STATE_DENYLIST)
                .with_state_flags(
                    tauri_plugin_window_state::StateFlags::all()
                        - tauri_plugin_window_state::StateFlags::VISIBLE,
                )
                .build(),
        )
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            None,
        ))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_store::Builder::new().build())
        .setup(|app| {
            if let Ok(log_dir) = tauri::Manager::path(app).app_log_dir() {
                log::info!(
                    target: "voicedeck::startup",
                    "Application starting (version={}, log_file={})",
                    app.package_info().version,
                    log_dir.join(format!("{}.log", logging::LOG_FILE_NAME)).display()
                );
            }
            i18n::setup(app.handle());
            menu::setup(app.handle())?;
            if let Err(error) = capsule::create(app.handle()) {
                log::error!("The capsule could not be set up: {error}");
            }
            if let Err(error) = ask_card::create(app.handle()) {
                log::error!("The ask card could not be set up: {error}");
            }
            if let Err(error) = dictation::setup(app.handle()) {
                log::error!(
                    "Dictation could not be set up (kind={}): {error}",
                    error.kind.code()
                );
                tauri::Manager::manage(app, dictation::SetupFailure(error));
            }
            tray::setup(app.handle())?;
            show_window_later(app.handle().clone());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            restore_defaults,
            set_language,
            get_system_language,
            uses_12_hour_clock,
            set_editable_focused,
            app_behavior::should_start_hidden,
            app_behavior::show_main_window,
            app_behavior::open_logs_folder,
            dictation::dictation_settings,
            dictation::dictation_failure,
            dictation::new_dictation_settings,
            dictation::save_dictation_settings,
            dictation::models::list_models,
            dictation::cloud_asr::list_cloud_asr_providers,
            dictation::cloud_asr::save_cloud_asr_provider,
            dictation::llm::list_llm_models,
            dictation::llm::list_llm_presets,
            dictation::llm::save_custom_llm_model,
            dictation::llm::delete_custom_llm_model,
            dictation::custom_llm::probe::test_llm_connection,
            dictation::custom_llm::probe::cancel_llm_connection_test,
            dictation::llm::check_system_translation_pairs,
            dictation::models::models_location,
            dictation::models::install_model,
            dictation::models::cancel_model_install,
            dictation::models::discard_model_download,
            dictation::models::delete_model,
            dictation::models::import_model,
            dictation::system_speech_assets::query_system_speech_assets,
            dictation::system_speech_assets::install_system_speech_asset,
            dictation::system_speech_assets::cancel_system_speech_asset_install,
            dictation::system_speech_assets::release_system_speech_asset,
            dictation::secrets::set_cloud_secret,
            dictation::secrets::delete_cloud_secret,
            dictation::secrets::has_cloud_secret,
            dictation::list_microphones,
            dictation::sound::list_output_devices,
            dictation::sound::preview_sound_cue,
            dictation::capabilities::platform_capabilities,
            dictation::system_audio::system_audio_availability,
            dictation::permissions::permissions,
            dictation::permissions::request_permission,
            dictation::permissions::open_permission_settings,
            dictation::cancel_dictation,
            dictation::pause_shortcuts,
            dictation::resume_shortcuts,
            dictation::key_capture::start_shortcut_recording,
            dictation::key_capture::stop_shortcut_recording,
            dictation::restart_dictation,
            capsule::hide_capsule,
            ask_card::ask_card_ready,
            ask_card::hide_ask_card,
            ask_card::resize_ask_card,
            ask_card::start_ask_card_drag,
            ask_card::copy_ask_card_text,
            ask_card::open_ask_settings,
            dictation::conflicts::capsule_ready,
            dictation::history::history_failure,
            dictation::history::list_history,
            dictation::history::update_history_text,
            dictation::history_retranscribe::retranscribe_history,
            dictation::history::delete_history,
            dictation::history::clear_history,
            dictation::history::open_recordings_folder,
            dictation::history::read_history_audio,
            dictation::history_export::export_history_audio,
            dictation::history_export::export_history_text,
            dictation::history_export::export_history_archive,
            dictation::dictionary::list_dictionary,
            dictation::dictionary::add_dictionary_word,
            dictation::dictionary::update_dictionary_word,
            dictation::dictionary::delete_dictionary_words,
            dictation::dictionary::clear_dictionary,
            dictation::dictionary_io::preview_dictionary_import,
            dictation::dictionary_io::confirm_dictionary_import,
            dictation::dictionary_io::cancel_dictionary_import,
            dictation::dictionary_io::export_dictionary,
            dictation::learning::list_learning_state,
            dictation::learning::accept_learning_candidate,
            dictation::learning::reject_learning_candidate,
            dictation::learning::clear_learning_data,
        ])
        .build(tauri::generate_context!())
        .expect("error while running tauri application");
    app_behavior::setup_dock_policy(app).run(on_event);
}

#[cfg(test)]
#[path = "lib_tests.rs"]
mod tests;
