//! Sets up the desktop dictation runtime, stores, helpers, and persisted settings store access.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use asr_cloud::CloudAsrConfig;
use asr_local::RecognitionTuning;
use audio::{AudioConfig, MicrophoneSource, SystemAudioSource};
use configuration::ProductConfig;
use dictation_api::{AudioSource, HistoryStore, LearningStore, ModelStore, SoundCuePlayer};
use dictation_types::{AppError, AppResult};
use llm_cloud::CloudLlmConfig;
use llm_local::LlmLocalConfig;
use model_store::{LocalModelStore, ModelCatalog, ModelsConfig, resolve_local_caches};
use pipeline::{PipelineConfig, PipelineEvent};
use runtime::{DictationRuntime, RuntimeConfig, RuntimeDeps, RuntimeEvent};
use storage::{DictionaryFile, LearningFile};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_store::StoreExt;

use super::overlay::{CapsuleTracker, OverlayPrefs, follow_in_ask_card, follow_in_capsule};
use super::programs::{llm_helpers_beside_current_program, workers_beside_current_program};
use super::saved::SavedDictation;
use super::views::DictationView;
use super::{
    CATALOG_FILE, Dictation, PRODUCT_FILE, SAVED_KEY, cloud_asr, conflicts, custom_llm, dictionary,
    history, key_capture, llm, models, platform, saved_hotkeys, sound,
};

/// Puts dictation together and starts it with the saved settings, if there are any yet.
pub(crate) fn setup(app: &AppHandle) -> AppResult<()> {
    let product = ProductConfig::from_json(PRODUCT_FILE)?;
    let data_dir = app_data(app)?;
    let platform = platform::new(&product, &data_dir)?;
    let audio_config = product.package::<AudioConfig>()?;
    let models_config = product.package::<ModelsConfig>()?;
    let folder = models_folder(app)?;
    let models = Arc::new(
        LocalModelStore::new(
            ModelCatalog::from_json(CATALOG_FILE)?,
            folder,
            &models_config.download,
            resolve_local_caches(&models_config.local_caches),
        )?
        .with_secrets(Arc::clone(&platform.secrets)),
    );
    let microphones = Arc::new(MicrophoneSource::new(
        audio_config.resampling.clone(),
        audio_config.capture.clone(),
    )?);
    let system_audio = Arc::new(SystemAudioSource::new(
        audio_config.resampling.clone(),
        audio_config.capture.clone(),
    )?);
    let audio_muter = sound::create_audio_muter(&data_dir);
    let sound_cues = sound::create_sound_cue_player(&audio_config)?;
    let history = history::HistoryStorage::open(&data_dir.join("history.db"));
    let recordings_dir = recordings_folder(app)?;
    let dictionary = match DictionaryFile::open(&data_dir.join("dictionary.db")) {
        Ok(dictionary) => {
            if let Err(error) = dictionary::migrate_legacy_json(
                &dictionary,
                &data_dir.join(dictionary::LEGACY_DICTIONARY_FILE),
            ) {
                log::warn!(
                    "The legacy dictionary file could not be migrated (kind={}): {error}",
                    error.kind.code()
                );
            }
            Some(Arc::new(dictionary))
        }
        Err(error) => {
            log::error!(
                "The dictionary could not be opened (kind={}): {error}",
                error.kind.code()
            );
            None
        }
    };
    let learning = match LearningFile::open(&data_dir.join("learning.db")) {
        Ok(learning) => Some(Arc::new(learning)),
        Err(error) => {
            log::error!(
                "The learning store could not be opened (kind={}): {error}",
                error.kind.code()
            );
            None
        }
    };
    let catalog = ModelCatalog::from_json(CATALOG_FILE)?;
    let workers = workers_beside_current_program()?;
    let recognition = product.package::<RecognitionTuning>()?;
    let worker_parent_check_ms = recognition.worker_parent_check_ms;
    let system_speech_assets_tuning = recognition.system_speech_assets.clone();
    let llm_helpers = llm_helpers_beside_current_program()?;
    let llm_config = product.package::<LlmLocalConfig>()?;
    let cloud_llm_config = product.package::<CloudLlmConfig>()?;
    let runtime_config = product.package::<RuntimeConfig>()?;
    let learning_config = runtime_config.learning.clone();
    let initial_paste = product
        .initial_settings
        .paste_shortcut
        .for_platform(platform.initial_hotkey_platform);
    let active_paste_shortcut = Arc::new(Mutex::new(initial_paste));
    let overlay_prefs = Arc::new(Mutex::new(OverlayPrefs::initial()));
    let events = app.clone();
    let event_paste_shortcut = Arc::clone(&active_paste_shortcut);
    let event_overlay_prefs = Arc::clone(&overlay_prefs);
    let capsule_tracker = Mutex::new(CapsuleTracker::default());
    let runtime = DictationRuntime::start(
        RuntimeDeps {
            audio: Arc::clone(&microphones) as Arc<dyn AudioSource>,
            system_audio: Some(Arc::clone(&system_audio) as Arc<dyn AudioSource>),
            injector: platform.injector.as_text_injector(),
            hotkeys: platform.hotkeys,
            models: Arc::clone(&models) as Arc<dyn ModelStore>,
            secrets: Some(Arc::clone(&platform.secrets)),
            catalog: catalog.clone(),
            workers: workers.clone(),
            llm_helpers: llm_helpers.clone(),
            llm_config: llm_config.clone(),
            cloud_llm_config: cloud_llm_config.clone(),
            cloud_config: product.package::<CloudAsrConfig>()?,
            pipeline_config: product.package::<PipelineConfig>()?,
            audio_config,
            recognition,
            config: runtime_config,
            history: history
                .file
                .clone()
                .map(|history| history as Arc<dyn HistoryStore>),
            recordings_dir: Some(recordings_dir.clone()),
            learning: learning
                .clone()
                .map(|learning| learning as Arc<dyn LearningStore>),
            audio_muter: Some(Arc::clone(&audio_muter)),
            sound_cues: Some(Arc::clone(&sound_cues) as Arc<dyn SoundCuePlayer>),
        },
        Arc::new(move |event: &RuntimeEvent| {
            let paste_shortcut = *event_paste_shortcut
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let prefs = *event_overlay_prefs
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            follow_in_capsule(
                &events,
                &capsule_tracker,
                prefs,
                Some(paste_shortcut),
                event,
            );
            follow_in_ask_card(&events, event);
            crate::tray::sync_runtime_event(&events, event);
            if matches!(
                event,
                RuntimeEvent::DismissRequested
                    | RuntimeEvent::Dictation(
                        PipelineEvent::ModeInputReady { .. }
                            | PipelineEvent::ModeOutputDelta { .. }
                    )
            ) {
                return;
            }
            let view = DictationView::from_runtime_event(event, Some(paste_shortcut));
            let _ = events.emit("dictation", view);
        }),
    );
    let llm_presets = crate::app_config().llm_presets;
    let loaded_custom_llms = match app.store(crate::SETTINGS) {
        Ok(store) => {
            let adapter = saved_hotkeys::TauriSettingsStore(store);
            cloud_asr::migration::migrate_legacy_cloud_asr_secrets(
                &adapter,
                &catalog,
                &*platform.secrets,
                SAVED_KEY,
            );
            custom_llm::load_and_migrate_custom_llms(
                &adapter,
                &llm_presets,
                &catalog,
                &*platform.secrets,
            )
        }
        Err(error) => {
            log::warn!("Could not open settings store for migration: {error}");
            Vec::new()
        }
    };
    let dictation = Dictation {
        runtime,
        product,
        catalog,
        workers,
        worker_parent_check_ms,
        system_speech_assets_tuning,
        llm_helpers,
        llm_config,
        cloud_llm_config,
        llm_presets,
        custom_llms: Mutex::new(loaded_custom_llms),
        llm_probe: Arc::new(llm::ProbeSlot::default()),
        models,
        microphones,
        system_audio,
        audio_muter,
        sound_cues,
        injector: platform.injector,
        permissions: platform.permissions,
        secrets: platform.secrets,
        installs: Arc::new(models::ActiveInstalls::default()),
        system_asset_installs: Mutex::new(HashMap::new()),
        history,
        recordings_dir,
        dictionary,
        pending_dictionary_import: Mutex::new(None),
        learning,
        learning_config,
        globe: platform.globe,
        recording_globe: key_capture::RecordingGlobeState::default(),
        conflicts: platform.conflicts,
        shortcut_permission: platform.shortcut_permission,
        shortcuts: platform.shortcuts,
        background_clipboard: platform.background_clipboard,
        paste_shortcuts: platform.paste_shortcuts,
        active_paste_shortcut,
        overlay_prefs,
        system_speech_assets: platform.system_speech_assets,
        initial_hotkey_platform: platform.initial_hotkey_platform,
    };
    match load_for_dictation(app, &dictation).map(|saved| dictation.apply(&saved)) {
        Some(Ok(())) => {}
        Some(Err(error)) => {
            log::error!(
                "The saved dictation settings could not be used (kind={}): {error}",
                error.kind.code()
            );
            dictation.release_globe_guard();
        }
        None => dictation.release_globe_guard(),
    }
    app.manage(dictation);
    conflicts::watch(app.clone());
    Ok(())
}

fn app_data(app: &AppHandle) -> AppResult<PathBuf> {
    app.path()
        .app_data_dir()
        .map_err(|err| AppError::storage(format!("there is no folder for app data: {err}")))
}

pub(super) fn models_folder(app: &AppHandle) -> AppResult<PathBuf> {
    Ok(app_data(app)?.join("models"))
}

fn recordings_folder(app: &AppHandle) -> AppResult<PathBuf> {
    Ok(app_data(app)?.join("recordings"))
}

pub(super) fn load(app: &AppHandle) -> Option<SavedDictation> {
    let value = app.store(crate::SETTINGS).ok()?.get(SAVED_KEY)?;
    serde_json::from_value(value).ok()
}

pub(super) fn load_for_dictation(app: &AppHandle, dictation: &Dictation) -> Option<SavedDictation> {
    let store = app.store(crate::SETTINGS).ok()?;
    let platform = dictation.initial_hotkey_platform;
    saved_hotkeys::load_from_tauri(
        store,
        SAVED_KEY,
        &dictation.product,
        &dictation.catalog,
        platform,
    )
}
