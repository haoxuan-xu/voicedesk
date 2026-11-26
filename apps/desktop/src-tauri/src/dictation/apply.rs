//! Applies validated desktop dictation settings to the globe guard, paste injector, active paste
//! shortcut tracker, and runtime worker without performing redundant history retention pruning.

use std::sync::{Mutex, PoisonError};

use configuration::{DesktopPlatform, ProductConfig};
use dictation_types::{
    AppResult, ModelDescriptor, ModifierKey, PasteRestoreWaits, PasteShortcut, Term,
};
use model_store::ModelCatalog;
use runtime::{DictationRuntime, DictationSetup};

use super::key_capture::RecordingGlobeState;
use super::overlay::OverlayPrefs;
use super::platform::GlobeGuard;
use super::saved::SavedDictation;

#[allow(clippy::too_many_arguments)]
pub(super) fn apply_saved_settings_with_custom_llms(
    product: &ProductConfig,
    catalog: &ModelCatalog,
    initial_hotkey_platform: DesktopPlatform,
    globe: Option<&dyn GlobeGuard>,
    recording_globe: Option<&RecordingGlobeState>,
    active_paste_shortcut: &Mutex<PasteShortcut>,
    overlay_prefs: Option<&Mutex<OverlayPrefs>>,
    configure_paste: impl FnOnce(PasteRestoreWaits, PasteShortcut) -> AppResult<()>,
    terms: Vec<Term>,
    custom_llms: Vec<ModelDescriptor>,
    runtime: &DictationRuntime,
    saved: &SavedDictation,
) -> AppResult<OverlayPrefs> {
    let app_initial = crate::app_config().initial_settings;
    let applied =
        saved.apply_on_catalog(product, &app_initial, initial_hotkey_platform, catalog)?;
    let fn_alone = applied
        .settings
        .hotkeys
        .iter()
        .any(|hotkey| hotkey.key.is_none() && hotkey.modifiers.as_slice() == [ModifierKey::Fn]);
    if let Some(recording_globe) = recording_globe {
        recording_globe.sync_bindings(fn_alone, globe);
    } else if let Some(globe) = globe {
        if fn_alone {
            if let Err(error) = globe.hold() {
                log::warn!(
                    "The Globe key's own action stays on (kind={}): {error}",
                    error.kind.code()
                );
            }
        } else {
            globe.release();
        }
    }
    configure_paste(applied.paste_restore_waits, applied.paste_shortcut)?;
    *active_paste_shortcut
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = applied.paste_shortcut;
    let prefs = OverlayPrefs {
        enabled: applied.show_overlay,
        position: applied.overlay_position,
    };
    if let Some(overlay_prefs) = overlay_prefs {
        *overlay_prefs.lock().unwrap_or_else(PoisonError::into_inner) = prefs;
    }
    runtime.configure(DictationSetup {
        settings: applied.settings,
        fillers: applied.fillers,
        terms,
        correction_prompt: applied.correction_prompt,
        correction_dictionary_template: applied.correction_dictionary_template,
        modes: applied.modes,
        cloud_asrs: applied.cloud_asrs,
        custom_llms,
        learning_enabled: applied.learning_enabled,
    });
    Ok(prefs)
}

#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(super) fn apply_saved_settings(
    product: &ProductConfig,
    initial_hotkey_platform: DesktopPlatform,
    globe: Option<&dyn GlobeGuard>,
    active_paste_shortcut: &Mutex<PasteShortcut>,
    configure_paste: impl FnOnce(PasteRestoreWaits, PasteShortcut) -> AppResult<()>,
    terms: Vec<Term>,
    runtime: &DictationRuntime,
    saved: &SavedDictation,
) -> AppResult<()> {
    let catalog = ModelCatalog::from_json(super::CATALOG_FILE)?;
    apply_saved_settings_with_custom_llms(
        product,
        &catalog,
        initial_hotkey_platform,
        globe,
        None,
        active_paste_shortcut,
        None,
        configure_paste,
        terms,
        Vec::new(),
        runtime,
        saved,
    )
    .map(|_| ())
}
