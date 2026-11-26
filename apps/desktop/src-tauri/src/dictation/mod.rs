//! Dictation: the runtime put together with this machine's microphone, keyboard,
//! clipboard and permissions, and the commands the page drives it with.

mod apply;
#[cfg(test)]
mod assembly_tests;
pub(crate) mod capabilities;
pub(crate) mod cloud_asr;
pub(crate) mod conflicts;
pub(crate) mod custom_llm;
pub(crate) mod dictionary;
mod dictionary_format;
pub(crate) mod dictionary_io;
mod file_dialog;
pub(crate) mod history;
pub(crate) mod history_export;
pub(crate) mod history_retranscribe;
pub(crate) mod key_capture;
pub(crate) mod learning;
pub(crate) mod llm;
#[cfg(all(test, target_os = "macos"))]
mod macos_shortcut_tests;
pub(crate) mod models;
mod overlay;
pub(crate) mod permissions;
mod platform;
#[cfg(test)]
mod privacy_and_dedup_tests;
pub(crate) mod problem;
mod programs;
mod saved;
mod saved_apply;
mod saved_hotkeys;
#[cfg(test)]
mod saved_migration_tests;
pub(crate) mod secrets;
mod setup;
pub(crate) mod sound;
pub(crate) mod system_audio;
pub(crate) mod system_speech_assets;
mod system_speech_progress;
#[cfg(test)]
mod tests;
mod tray_bridge;
mod views;

pub(crate) use setup::setup;
use setup::{load, load_for_dictation, models_folder};
pub(crate) use tray_bridge::{
    current_tray_shortcuts, is_user_shortcuts_paused, stop_dictation_from_tray,
    toggle_user_shortcuts_paused, trigger_ask_from_tray, trigger_dictation_from_tray,
    trigger_translate_from_tray,
};

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

#[cfg(test)]
use asr_cloud::CloudAsrConfig;
#[cfg(test)]
use asr_local::RecognitionTuning;
use asr_local::SystemSpeechAssetTuning;
#[cfg(test)]
use audio::AudioConfig;
use audio::{CpalSoundCuePlayer, MicrophoneSource, SystemAudioSource};
use configuration::{DesktopPlatform, ProductConfig};
#[cfg(test)]
use dictation_api::HistoryStore;
use dictation_api::{
    AudioSource, DictionaryStore, ModelStore, PermissionProvider, SecretStore, SystemAudioMuter,
};
use dictation_types::{
    AppError, AppResult, CancelToken, DownloadProgress, ErrorKind, InsertMethod, ModelId,
    PasteShortcut, PermissionKind, PermissionStatus, ProviderId, Term,
};
use engine_worker::WorkerCommand;
use llm_cloud::CloudLlmConfig;
use llm_local::{LlmLocalConfig, SubprocessCommand};
#[cfg(test)]
use model_store::ModelsConfig;
use model_store::{LocalModelStore, ModelCatalog};
#[cfg(test)]
use pipeline::PipelineConfig;
#[cfg(all(test, target_os = "macos"))]
use runtime::RuntimeEvent;
use runtime::{DictationRuntime, LearningConfig};
#[cfg(test)]
use runtime::{RuntimeConfig, RuntimeDeps};
use storage::{DictionaryFile, HistoryFile, LearningFile};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_store::StoreExt;

use overlay::OverlayPrefs;
use platform::{ConflictMonitor, GlobeGuard, PlatformInjector, ShortcutCapabilities};
use problem::{Problem, internal, problem, storage};
#[cfg(test)]
use programs::{
    ENGINE_WORKER_PROGRAM, LLAMA_CPP_LLM_ENGINE, LLAMA_CPP_LLM_PROGRAM, SYSTEM_LLM_ENGINE,
    SYSTEM_LLM_PROGRAM, SYSTEM_SPEECH_ENGINE, SYSTEM_SPEECH_PROGRAM, SYSTEM_TRANSLATE_ENGINE,
    SYSTEM_TRANSLATE_PROGRAM, llm_helpers_in, workers_in,
};
use saved::SavedDictation;
use views::{HistoryView, MicrophoneView, ModelView, PermissionView, ProgressView};

const SAVED_KEY: &str = "dictation";
const PRODUCT_FILE: &str = include_str!("../../../../../product.conf.json");
const CATALOG_FILE: &str = include_str!("../../../../../model-catalog.json");

pub(crate) struct Dictation {
    runtime: DictationRuntime,
    product: ProductConfig,
    catalog: ModelCatalog,
    workers: BTreeMap<ProviderId, WorkerCommand>,
    worker_parent_check_ms: u64,
    system_speech_assets_tuning: SystemSpeechAssetTuning,
    llm_helpers: BTreeMap<ProviderId, SubprocessCommand>,
    llm_config: LlmLocalConfig,
    cloud_llm_config: CloudLlmConfig,
    llm_presets: Vec<crate::LlmPresetConfig>,
    custom_llms: Mutex<Vec<custom_llm::SavedCustomLlm>>,
    llm_probe: Arc<llm::ProbeSlot>,
    models: Arc<LocalModelStore>,
    microphones: Arc<MicrophoneSource>,
    system_audio: Arc<SystemAudioSource>,
    audio_muter: Arc<dyn SystemAudioMuter>,
    sound_cues: Arc<CpalSoundCuePlayer>,
    injector: PlatformInjector,
    permissions: Arc<dyn PermissionProvider>,
    secrets: Arc<dyn SecretStore>,
    installs: Arc<models::ActiveInstalls>,
    system_asset_installs: Mutex<HashMap<String, CancelToken>>,
    history: history::HistoryStorage,
    recordings_dir: PathBuf,
    /// `None` when the file could not be opened; dictation works without it.
    dictionary: Option<Arc<DictionaryFile>>,
    pending_dictionary_import: Mutex<Option<dictionary_io::PendingDictionaryImport>>,
    /// `None` when the file could not be opened; dictation works without it.
    learning: Option<Arc<LearningFile>>,
    learning_config: LearningConfig,
    /// Keeps the system's own Globe action off while the shortcut is the Fn key alone.
    globe: Option<Box<dyn GlobeGuard>>,
    recording_globe: key_capture::RecordingGlobeState,
    conflicts: Option<Box<dyn ConflictMonitor>>,
    shortcut_permission: Option<PermissionKind>,
    shortcuts: ShortcutCapabilities,
    background_clipboard: bool,
    paste_shortcuts: Vec<PasteShortcut>,
    active_paste_shortcut: Arc<Mutex<PasteShortcut>>,
    overlay_prefs: Arc<Mutex<OverlayPrefs>>,
    system_speech_assets: bool,
    initial_hotkey_platform: DesktopPlatform,
}

impl Dictation {
    fn release_globe_guard(&self) {
        self.recording_globe.clear(self.globe.as_deref());
    }

    fn dictionary_terms(&self) -> Vec<Term> {
        let Some(dictionary) = &self.dictionary else {
            return Vec::new();
        };
        match dictionary.list_terms() {
            Ok(terms) => terms,
            Err(error) => {
                log::error!(
                    "The dictionary could not be read (kind={}): {error}",
                    error.kind.code()
                );
                Vec::new()
            }
        }
    }

    fn custom_llms_snapshot(&self) -> Vec<custom_llm::SavedCustomLlm> {
        self.custom_llms
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub(super) fn overlay_prefs(&self) -> OverlayPrefs {
        *self
            .overlay_prefs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn apply(&self, saved: &SavedDictation) -> AppResult<()> {
        let custom_descriptors =
            custom_llm::descriptors_for(&self.custom_llms_snapshot(), &self.llm_presets);
        apply::apply_saved_settings_with_custom_llms(
            &self.product,
            &self.catalog,
            self.initial_hotkey_platform,
            self.globe.as_deref(),
            Some(&self.recording_globe),
            &self.active_paste_shortcut,
            Some(&self.overlay_prefs),
            |waits, shortcut| self.injector.configure_paste(waits, shortcut),
            self.dictionary_terms(),
            custom_descriptors,
            &self.runtime,
            saved,
        )
        .map(|_| ())
    }
}

/// Puts the user's own Globe key setting back as the app ends, stopping any active recording first.
pub(crate) fn release_globe(app: &AppHandle) {
    if let Some(dictation) = app.try_state::<Dictation>() {
        if dictation.recording_globe.is_recording() {
            let _ = dictation.runtime.stop_key_capture();
        }
        dictation.release_globe_guard();
    }
}

/// Stops an active native shortcut recording session when the main window blurs or hides.
pub(crate) fn stop_shortcut_recording_if_active(app: &AppHandle) {
    key_capture::stop_if_active(app);
}

/// Why dictation could not be set up, kept for the commands to report.
pub(crate) struct SetupFailure(pub(crate) AppError);

/// Dictation may have failed to set up; the commands then say so instead of failing hard.
fn state(app: &AppHandle) -> Result<tauri::State<'_, Dictation>, Problem> {
    app.try_state::<Dictation>().ok_or_else(|| {
        app.try_state::<SetupFailure>().map_or_else(
            || internal("dictation could not be set up"),
            |failure| Problem::from(&failure.0),
        )
    })
}

/// Why dictation could not be set up, or nothing when it was.
#[tauri::command]
pub(crate) fn dictation_failure(app: AppHandle) -> Option<Problem> {
    app.try_state::<SetupFailure>()
        .map(|failure| Problem::from(&failure.0))
}

#[tauri::command]
pub(crate) fn dictation_settings(app: AppHandle) -> Option<SavedDictation> {
    let mut saved = match app.try_state::<Dictation>() {
        Some(dictation) => load_for_dictation(&app, &dictation),
        None => load(&app),
    }?;
    let initial = crate::app_config().initial_settings;
    saved.launch_at_login = Some(crate::app_behavior::reconcile_launch_at_login(
        &app,
        saved.launch_at_login,
        initial.launch_at_login,
    ));
    Some(saved)
}

/// Settings for a new user who speaks `languages`, not saved yet.
#[tauri::command]
pub(crate) fn new_dictation_settings(
    app: AppHandle,
    languages: Vec<String>,
) -> Result<SavedDictation, Problem> {
    let app_initial = crate::app_config().initial_settings;
    let dictation = state(&app)?;
    SavedDictation::for_new_user_on(
        &dictation.product,
        &app_initial,
        dictation.initial_hotkey_platform,
        languages,
    )
    .map_err(problem)
}

#[tauri::command]
pub(crate) fn save_dictation_settings(
    app: AppHandle,
    settings: SavedDictation,
) -> Result<(), Problem> {
    let dictation = state(&app)?;
    let initial = crate::app_config().initial_settings;
    let previous = load_for_dictation(&app, &dictation);
    let previous_launch = previous
        .as_ref()
        .and_then(|saved| saved.launch_at_login)
        .unwrap_or(initial.launch_at_login);
    let next_launch = settings.launch_at_login.unwrap_or(initial.launch_at_login);
    dictation.apply(&settings).map_err(problem)?;
    if !dictation.overlay_prefs().enabled {
        crate::capsule::hide(&app);
    }
    crate::app_behavior::sync_launch_at_login(&app, next_launch, previous_launch != next_launch)
        .map_err(problem)?;
    let store = app.store(crate::SETTINGS).map_err(storage)?;
    let platform = dictation.initial_hotkey_platform;
    saved_hotkeys::save_to_tauri(store, SAVED_KEY, &settings, platform).map_err(problem)?;
    let show_tray_icon = settings.show_tray_icon.unwrap_or(initial.show_tray_icon);
    let tray_shortcuts = tray_bridge::tray_shortcuts_from_saved(&settings.hotkeys, platform);
    crate::tray::sync_settings(&app, show_tray_icon, tray_shortcuts);
    Ok(())
}

#[tauri::command]
pub(crate) fn list_microphones(app: AppHandle) -> Result<Vec<MicrophoneView>, Problem> {
    let devices = state(&app)?.microphones.list_devices().map_err(problem)?;
    Ok(devices.iter().map(MicrophoneView::from).collect())
}

/// Cancels an active dictation/ask run if dictation has been initialized.
pub(crate) fn cancel_if_active(app: &AppHandle) {
    if let Some(dictation) = app.try_state::<Dictation>() {
        dictation.runtime.cancel();
    }
}

/// Registers or releases the global Escape watcher for dismissing an open ask card.
pub(crate) fn set_dismiss_escape(app: &AppHandle, active: bool) {
    if let Some(dictation) = app.try_state::<Dictation>() {
        dictation.runtime.set_dismiss_escape(active);
    }
}

/// Copies `text` to the system clipboard using the platform injector so non-activating floating
/// windows can copy without requiring webview focus.
pub(crate) fn copy_text(app: &AppHandle, text: &str) -> Result<(), Problem> {
    let dictation = state(app)?;
    dictation
        .injector
        .as_text_injector()
        .insert(text, InsertMethod::CopyOnly)
        .map(|_| ())
        .map_err(problem)
}

#[tauri::command]
pub(crate) fn cancel_dictation(app: AppHandle) -> Result<(), Problem> {
    state(&app)?.runtime.cancel();
    Ok(())
}

/// Temporarily stops watching global shortcuts while the user records a new shortcut binding.
#[tauri::command]
pub(crate) async fn pause_shortcuts(app: AppHandle) -> Result<(), Problem> {
    tauri::async_runtime::spawn_blocking(move || {
        let dictation = state(&app)?;
        key_capture::begin_web_recording_session(
            &dictation.runtime,
            &dictation.recording_globe,
            dictation.globe.as_deref(),
        )
        .map_err(problem)
    })
    .await
    .map_err(internal)?
}

/// Resumes watching global shortcuts once shortcut recording finishes or is cancelled.
#[tauri::command]
pub(crate) async fn resume_shortcuts(app: AppHandle) -> Result<(), Problem> {
    tauri::async_runtime::spawn_blocking(move || {
        let dictation = state(&app)?;
        key_capture::finish_recording(
            &dictation.runtime,
            &dictation.recording_globe,
            dictation.globe.as_deref(),
        )
        .map_err(problem)
    })
    .await
    .map_err(internal)?
}

/// Re-applies saved dictation settings when interface language changes so untouched default
/// prompts update in the active runtime immediately.
pub(crate) fn reapply_saved(app: &AppHandle) {
    let Some(dictation) = app.try_state::<Dictation>() else {
        return;
    };
    let Some(saved) = load_for_dictation(app, &dictation) else {
        return;
    };
    if let Err(error) = dictation.apply(&saved) {
        eprintln!(
            "Could not re-apply dictation settings after language change ({}): {}",
            error.kind, error.message
        );
    }
}

/// Applies the saved settings again, for example after a permission was granted so shortcuts are
/// watched again.
#[tauri::command]
pub(crate) fn restart_dictation(app: AppHandle) -> Result<(), Problem> {
    let dictation = state(&app)?;
    match load_for_dictation(&app, &dictation) {
        Some(saved) => dictation.apply(&saved).map_err(problem),
        None => Ok(()),
    }
}
