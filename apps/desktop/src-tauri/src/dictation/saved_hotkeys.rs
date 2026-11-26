use std::collections::BTreeSet;
use std::sync::Arc;

use configuration::{DesktopPlatform, ProductConfig};
use dictation_types::{
    AppError, AppResult, HotkeyBinding, HotkeyTriggerMode, KeyCode, ModeId, ModifierKey,
    RecordingSource,
};
use model_store::ModelCatalog;
use serde_json::Value;
use tauri_plugin_store::Store;

use super::cloud_asr::migration::migrate_legacy_asr_settings;
use super::saved::{
    ASK_MODE_ID, ASK_SHORTCUT_ID, SavedDictation, SavedHotkey, TRANSLATE_MODE_ID,
    TRANSLATE_SHORTCUT_ID,
};

pub(super) const MACOS_TRANSLATE_HOTKEY_MIGRATED_KEY: &str = "macosTranslateHotkeyMigrated";
pub(super) const LEGACY_CORRECTION_PROMPT_MIGRATED_KEY: &str = "legacyCorrectionPromptMigrated";

pub(super) trait SettingsStore {
    fn get(&self, key: &str) -> Option<Value>;
    fn set(&self, key: &str, value: Value);
    fn save(&self) -> AppResult<()>;
}

pub(super) struct TauriSettingsStore(pub(super) Arc<Store<tauri::Wry>>);

pub(super) fn load_from_tauri(
    store: Arc<Store<tauri::Wry>>,
    saved_key: &str,
    product: &ProductConfig,
    catalog: &ModelCatalog,
    platform: DesktopPlatform,
) -> Option<SavedDictation> {
    load_dictation_from_store_with_catalog(
        &TauriSettingsStore(store),
        saved_key,
        product,
        catalog,
        platform,
    )
}

pub(super) fn save_to_tauri(
    store: Arc<Store<tauri::Wry>>,
    saved_key: &str,
    settings: &SavedDictation,
    platform: DesktopPlatform,
) -> AppResult<()> {
    save_dictation_to_store(&TauriSettingsStore(store), saved_key, settings, platform)
}

impl SettingsStore for TauriSettingsStore {
    fn get(&self, key: &str) -> Option<Value> {
        self.0.get(key)
    }

    fn set(&self, key: &str, value: Value) {
        self.0.set(key, value);
    }

    fn save(&self) -> AppResult<()> {
        self.0
            .save()
            .map_err(|error| AppError::storage(error.to_string()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum ShortcutModifierKey {
    Sided(ModifierKey),
    Control,
    Alt,
    Shift,
    Meta,
    Fn,
    CapsLock,
    MouseSideBack,
    MouseSideForward,
}

fn is_legacy_macos_translate_hotkey(binding: &HotkeyBinding) -> bool {
    binding.id.as_str() == TRANSLATE_SHORTCUT_ID
        && binding.key == Some(KeyCode::Space)
        && binding.trigger_mode == HotkeyTriggerMode::ToggleOnPress
        && binding.modifiers.iter().copied().collect::<BTreeSet<_>>()
            == BTreeSet::from([ModifierKey::LeftControl, ModifierKey::LeftAlt])
}

/// Key identity for duplicate-shortcut detection: Wayland collapses left and right modifiers.
pub(super) fn shortcut_signature(
    binding: &HotkeyBinding,
    platform: DesktopPlatform,
) -> (BTreeSet<ShortcutModifierKey>, Option<KeyCode>) {
    let mods = binding
        .modifiers
        .iter()
        .map(|&modifier| {
            if platform != DesktopPlatform::LinuxWayland {
                return ShortcutModifierKey::Sided(modifier);
            }
            match modifier {
                ModifierKey::LeftControl | ModifierKey::RightControl => {
                    ShortcutModifierKey::Control
                }
                ModifierKey::LeftAlt | ModifierKey::RightAlt => ShortcutModifierKey::Alt,
                ModifierKey::LeftShift | ModifierKey::RightShift => ShortcutModifierKey::Shift,
                ModifierKey::LeftMeta | ModifierKey::RightMeta => ShortcutModifierKey::Meta,
                ModifierKey::Fn => ShortcutModifierKey::Fn,
                ModifierKey::CapsLock => ShortcutModifierKey::CapsLock,
                ModifierKey::MouseSideBack => ShortcutModifierKey::MouseSideBack,
                ModifierKey::MouseSideForward => ShortcutModifierKey::MouseSideForward,
            }
        })
        .collect();
    (mods, binding.key.clone())
}

fn collides_with(
    hotkeys: &[SavedHotkey],
    skip_index: Option<usize>,
    target_sig: &(BTreeSet<ShortcutModifierKey>, Option<KeyCode>),
    platform: DesktopPlatform,
) -> bool {
    hotkeys
        .iter()
        .enumerate()
        .filter(|(at, _)| Some(*at) != skip_index)
        .filter_map(|(_, hotkey)| hotkey.binding().ok())
        .any(|existing| shortcut_signature(&existing, platform) == *target_sig)
}

/// Replaces the legacy auto-injected macOS translate shortcut (Left Control + Left Option + Space,
/// toggle-on-press) with the current macOS initial translate shortcut unless it would collide with
/// another saved shortcut. Returns whether `hotkeys` was modified.
pub(super) fn migrate_legacy_macos_translate_hotkey(
    hotkeys: &mut [SavedHotkey],
    product: &ProductConfig,
    platform: DesktopPlatform,
) -> bool {
    if platform != DesktopPlatform::Macos {
        return false;
    }
    let Some(initial_translate) = product
        .initial_settings
        .hotkeys
        .for_platform(platform)
        .iter()
        .find(|binding| binding.id.as_str() == TRANSLATE_SHORTCUT_ID)
    else {
        return false;
    };
    let Some(index) = hotkeys.iter().position(|hotkey| {
        hotkey
            .binding()
            .ok()
            .as_ref()
            .is_some_and(is_legacy_macos_translate_hotkey)
    }) else {
        return false;
    };
    let target_sig = shortcut_signature(initial_translate, platform);
    if collides_with(hotkeys, Some(index), &target_sig, platform) {
        return false;
    }
    hotkeys[index] = SavedHotkey::from(initial_translate);
    true
}

pub(super) fn fill_missing_hotkeys(
    hotkeys: &mut Vec<SavedHotkey>,
    product: &ProductConfig,
    platform: DesktopPlatform,
) {
    if hotkeys.is_empty() {
        return;
    }
    let platform_initials = product.initial_settings.hotkeys.for_platform(platform);
    for shortcut_id in [TRANSLATE_SHORTCUT_ID, ASK_SHORTCUT_ID] {
        if hotkeys.iter().any(|hotkey| hotkey.id == shortcut_id) {
            continue;
        }
        let Some(initial) = platform_initials
            .iter()
            .find(|binding| binding.id.as_str() == shortcut_id)
        else {
            continue;
        };
        let target_sig = shortcut_signature(initial, platform);
        if !collides_with(hotkeys, None, &target_sig, platform) {
            hotkeys.push(SavedHotkey::from(initial));
        }
    }
}

/// Migrates a persisted `system-audio` recording source back to `microphone`. Returns whether
/// `saved` was modified.
pub(super) fn migrate_system_audio_recording_source(saved: &mut SavedDictation) -> bool {
    if saved.recording_source.as_deref() == Some(RecordingSource::SystemAudio.as_str()) {
        saved.recording_source = Some(RecordingSource::Microphone.as_str().to_owned());
        return true;
    }
    false
}

const PREVIOUS_SHIPPED_ENGLISH_CORRECTION_PROMPT: &str = "Fix speech recognition mistakes such as misheard words, homophones, typos, and punctuation in the following dictated text. Keep the original language, meaning, and tone. Do not add, remove, summarize, or answer anything. Output only the corrected text.";

/// Clears the legacy hardcoded English correction prompt that earlier versions persisted for
/// every new user, so untouched prompts follow the active interface language.
fn migrate_legacy_correction_prompt(saved: &mut SavedDictation, legacy_prompt: &str) -> bool {
    let is_legacy = matches!(
        saved.correction_prompt.as_deref(),
        Some(prompt)
            if prompt == legacy_prompt || prompt == PREVIOUS_SHIPPED_ENGLISH_CORRECTION_PROMPT
    );
    if is_legacy {
        saved.correction_prompt = None;
        return true;
    }
    false
}

/// Loads saved dictation settings, runs one-time migrations (persisting migrated `system-audio`
/// back to `microphone`, migrating legacy ASR model/fallback fields to engine-tiered fields,
/// clearing the legacy hardcoded English correction prompt when untouched, and on macOS migrating
/// the legacy translate hotkey with its flag when absent), then fills any missing fields in
/// memory.
#[cfg(test)]
pub(super) fn load_dictation_from_store(
    store: &dyn SettingsStore,
    saved_key: &str,
    product: &ProductConfig,
    platform: DesktopPlatform,
) -> Option<SavedDictation> {
    let catalog = ModelCatalog::from_json(super::CATALOG_FILE).ok()?;
    load_dictation_from_store_with_catalog(store, saved_key, product, &catalog, platform)
}

pub(super) fn load_dictation_from_store_with_catalog(
    store: &dyn SettingsStore,
    saved_key: &str,
    product: &ProductConfig,
    catalog: &ModelCatalog,
    platform: DesktopPlatform,
) -> Option<SavedDictation> {
    let value = store.get(saved_key)?;
    let mut saved: SavedDictation = serde_json::from_value(value).ok()?;
    let needs_macos_hotkey_migration = platform == DesktopPlatform::Macos
        && store.get(MACOS_TRANSLATE_HOTKEY_MIGRATED_KEY) != Some(Value::Bool(true));
    let needs_legacy_prompt_migration =
        store.get(LEGACY_CORRECTION_PROMPT_MIGRATED_KEY) != Some(Value::Bool(true));

    let mut settings_changed = migrate_system_audio_recording_source(&mut saved);
    if needs_macos_hotkey_migration
        && migrate_legacy_macos_translate_hotkey(&mut saved.hotkeys, product, platform)
    {
        settings_changed = true;
    }
    if migrate_legacy_asr_settings(&mut saved, catalog) {
        settings_changed = true;
    }
    let legacy_prompt_migrated = needs_legacy_prompt_migration
        && migrate_legacy_correction_prompt(
            &mut saved,
            &crate::app_config().initial_settings.correction_prompt,
        );
    if legacy_prompt_migrated {
        settings_changed = true;
    }

    if settings_changed || needs_macos_hotkey_migration {
        let serialized = if settings_changed {
            match serde_json::to_value(&saved) {
                Ok(next) => Some(next),
                Err(error) => {
                    log::warn!("The migrated dictation settings could not be serialized: {error}");
                    None
                }
            }
        } else {
            None
        };
        if !settings_changed || serialized.is_some() {
            if let Some(next) = serialized {
                store.set(saved_key, next);
            }
            if needs_macos_hotkey_migration {
                store.set(MACOS_TRANSLATE_HOTKEY_MIGRATED_KEY, Value::Bool(true));
            }
            if legacy_prompt_migrated {
                store.set(LEGACY_CORRECTION_PROMPT_MIGRATED_KEY, Value::Bool(true));
            }
            if let Err(error) = store.save() {
                log::warn!(
                    "The migrated dictation settings could not be saved (kind={}): {error}",
                    error.kind.code()
                );
            }
        }
    }

    saved.fill_missing_defaults(product, platform);
    Some(saved)
}

/// Persists validated dictation settings to `store` and omits legacy model-ordered and
/// engine-only fallback fields so user-saved choices are never overwritten by legacy migration.
pub(super) fn save_dictation_to_store(
    store: &dyn SettingsStore,
    saved_key: &str,
    settings: &SavedDictation,
    platform: DesktopPlatform,
) -> AppResult<()> {
    let mut clean = settings.clone();
    clean.model = None;
    clean.fallback_models.clear();
    clean.fallback_engines.clear();
    let value = serde_json::to_value(&clean)
        .map_err(|error| AppError::storage(format!("could not serialize settings: {error}")))?;
    store.set(saved_key, value);
    if platform == DesktopPlatform::Macos {
        store.set(MACOS_TRANSLATE_HOTKEY_MIGRATED_KEY, Value::Bool(true));
    }
    store.set(LEGACY_CORRECTION_PROMPT_MIGRATED_KEY, Value::Bool(true));
    store.save()
}

pub(super) fn build_runtime_hotkeys(
    hotkeys: &[SavedHotkey],
    platform: DesktopPlatform,
) -> AppResult<Vec<HotkeyBinding>> {
    let mut bindings = Vec::with_capacity(hotkeys.len());
    let mut seen_ids = BTreeSet::new();
    let mut seen_chords = BTreeSet::new();
    for hotkey in hotkeys {
        let mut binding = hotkey.binding()?;
        if !seen_ids.insert(binding.id.as_str().to_owned()) {
            return Err(AppError::validation(format!(
                "duplicate shortcut id '{}'",
                binding.id
            )));
        }
        if !seen_chords.insert(shortcut_signature(&binding, platform)) {
            return Err(AppError::validation(
                "two shortcuts cannot use the same key combination",
            ));
        }
        if binding.id.as_str() == TRANSLATE_SHORTCUT_ID {
            binding.mode_id = Some(ModeId::new(TRANSLATE_MODE_ID));
        } else if binding.id.as_str() == ASK_SHORTCUT_ID {
            binding.mode_id = Some(ModeId::new(ASK_MODE_ID));
        }
        bindings.push(binding);
    }
    Ok(bindings)
}
