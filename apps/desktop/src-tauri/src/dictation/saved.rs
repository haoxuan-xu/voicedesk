use std::collections::BTreeMap;

use configuration::{DesktopPlatform, ProductConfig};
use dictation_types::{
    AppError, AppResult, HotkeyBinding, KeyCode, Languages, ModelDescriptor, PasteRestoreWaits,
    PasteShortcut, ShortcutId, UserSettings,
};
use pipeline::FillerLists;
use runtime::ModeSetup;
use serde::{Deserialize, Serialize};

use crate::capsule::OverlayPosition;

use super::saved_hotkeys::fill_missing_hotkeys;

pub(crate) const DICTATE_SHORTCUT_ID: &str = "dictate";
pub(crate) const TRANSLATE_SHORTCUT_ID: &str = "translate";
pub(crate) const TRANSLATE_MODE_ID: &str = "translate";
pub(super) const TRANSLATE_MODE_NAME: &str = "Translate";
pub(crate) const ASK_SHORTCUT_ID: &str = "ask";
pub(crate) const ASK_MODE_ID: &str = "ask";
pub(super) const ASK_MODE_NAME: &str = "Ask";

/// Distinguishes a field omitted from legacy JSON (`None`) from one explicitly present
/// (including explicit `null`, decoded as `Some(None)`).
fn deserialize_present_nullable<'de, D>(deserializer: D) -> Result<Option<Option<u32>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<u32>::deserialize(deserializer).map(Some)
}

/// Selected cloud speech recognition configuration (provider + model + optional region/endpoint).
/// Credentials are stored exclusively in the OS `SecretStore`, never in settings files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SavedCloudAsr {
    pub provider: String,
    pub model: String,
    #[serde(default)]
    pub region: Option<String>,
    #[serde(default)]
    pub endpoint: Option<String>,
}

/// Remembered model and region/endpoint settings for one cloud ASR provider (no secrets).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SavedCloudAsrProviderConfig {
    pub model: String,
    #[serde(default)]
    pub region: Option<String>,
    #[serde(default)]
    pub endpoint: Option<String>,
}

/// One ordered fallback speech recognition entry: engine plus its concrete model/provider
/// configuration (system recognition has no model).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "engine", rename_all = "camelCase")]
pub(crate) enum SavedFallback {
    System,
    #[serde(rename_all = "camelCase")]
    Local {
        model_id: String,
    },
    #[serde(rename_all = "camelCase")]
    Cloud {
        provider: String,
        model: String,
        #[serde(default)]
        region: Option<String>,
        #[serde(default)]
        endpoint: Option<String>,
    },
}

impl SavedFallback {
    pub(crate) fn from_cloud(cloud: &SavedCloudAsr) -> Option<Self> {
        let provider = cloud.provider.trim();
        let model = cloud.model.trim();
        if provider.is_empty() || model.is_empty() {
            return None;
        }
        Some(Self::Cloud {
            provider: provider.to_owned(),
            model: model.to_owned(),
            region: cloud
                .region
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(ToOwned::to_owned),
            endpoint: cloud
                .endpoint
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(ToOwned::to_owned),
        })
    }

    pub(crate) fn as_cloud(&self) -> Option<SavedCloudAsr> {
        match self {
            Self::Cloud {
                provider,
                model,
                region,
                endpoint,
            } => Some(SavedCloudAsr {
                provider: provider.clone(),
                model: model.clone(),
                region: region.clone(),
                endpoint: endpoint.clone(),
            }),
            Self::System | Self::Local { .. } => None,
        }
    }
}

/// The dictation settings as the page edits them and the settings file keeps them.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SavedDictation {
    /// Language tags in order of preference.
    pub languages: Vec<String>,
    /// Selected primary speech recognition engine (`system`, `local`, or `cloud`); `None` until chosen.
    #[serde(default)]
    pub engine: Option<String>,
    /// Selected on-device speech model catalog ID for the `local` engine; `None` until chosen.
    #[serde(default)]
    pub local_model: Option<String>,
    /// Selected cloud provider + model configuration for the `cloud` engine; `None` until configured.
    #[serde(default)]
    pub cloud_asr: Option<SavedCloudAsr>,
    /// Remembered per-provider cloud ASR configurations keyed by provider ID.
    #[serde(default)]
    pub cloud_asr_providers: BTreeMap<String, SavedCloudAsrProviderConfig>,
    /// Ordered backup speech recognition entries (engine + concrete model/provider), allowing
    /// multiple distinct models under the same engine.
    #[serde(default)]
    pub fallbacks: Vec<SavedFallback>,
    /// Engine-only backup speech list from older settings files; cleared on load migration and
    /// omitted when saving.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fallback_engines: Vec<String>,
    /// Single-model primary speech catalog ID from older settings files; cleared on load migration
    /// and omitted when saving.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Model-ordered backup speech catalog IDs from older settings files; cleared on load
    /// migration and omitted when saving.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fallback_models: Vec<String>,
    /// `microphone` or `system-audio`; missing from settings saved before it existed, which then
    /// start from what a new user starts with.
    #[serde(default)]
    pub recording_source: Option<String>,
    /// `None` records from the system default.
    pub microphone: Option<String>,
    /// Whether other system audio is muted while recording; `None` in settings saved before this
    /// field existed, falling back to the product's initial setting.
    #[serde(default)]
    pub mute_other_audio_while_recording: Option<bool>,
    /// Whether start/stop/error sound cues play; `None` in settings saved before this field
    /// existed, falling back to the product's initial setting.
    #[serde(default)]
    pub sound_cue_enabled: Option<bool>,
    /// Selected output device ID for sound cues; `None` follows the system default output device.
    #[serde(default)]
    pub output_device: Option<String>,
    /// Sound cue volume percentage (`0..=100`); `None` in settings saved before this field
    /// existed, falling back to the product's initial setting.
    #[serde(default)]
    pub sound_cue_volume: Option<u8>,
    pub insert_method: String,
    /// `standard`, `ctrl-shift-v`, or `shift-insert`; missing from settings saved before it
    /// existed, which then start from what a new user starts with.
    #[serde(default)]
    pub paste_shortcut: Option<String>,
    /// `live`, `while-speaking`, or `at-the-end`; missing from settings saved before it existed,
    /// which then start from what a new user starts with.
    #[serde(default)]
    pub output_timing: Option<String>,
    /// One of the Chinese scripts, or `None` to leave Chinese as the model wrote it; missing from
    /// settings saved before it existed.
    #[serde(default)]
    pub chinese_script: Option<String>,
    pub paste_restore_waits: SavedWaits,
    /// How long the speech model may go unused before it is unloaded; `None` keeps it loaded.
    pub model_idle_unload_secs: Option<u64>,
    /// Whether completed dictations and recordings are kept in local history; `None` in older
    /// settings files falls back to the product's initial value.
    #[serde(default)]
    pub history_enabled: Option<bool>,
    /// Days to keep history entries: `Some(Some(n))` keeps them for `n` days, `Some(None)` keeps
    /// them forever; outer `None` means missing from settings saved before this field existed and
    /// falls back to the product's initial value.
    #[serde(
        default,
        deserialize_with = "deserialize_present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub history_retention_days: Option<Option<u32>>,
    /// Days to keep recordings: `Some(Some(0))` turns recording saving off, `Some(Some(n))` keeps
    /// them for `n` days, `Some(None)` keeps them forever; outer `None` means missing from
    /// settings saved before this field existed and falls back to the product's initial value.
    #[serde(
        default,
        deserialize_with = "deserialize_present_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub audio_retention_days: Option<Option<u32>>,
    /// Encoding used when keeping recordings on disk (`wav-pcm16` or `mp3`); `None` in older
    /// settings files falls back to the product's initial format.
    #[serde(default)]
    pub audio_format: Option<String>,
    pub hotkeys: Vec<SavedHotkey>,
    pub remove_fillers: bool,
    pub custom_fillers: Vec<SavedFiller>,
    /// Whether the capsule says when another application watches keys; `None` until the user
    /// decides, which follows what the product starts a user with.
    #[serde(default)]
    pub shortcut_shared_notice: Option<bool>,
    /// Whether the floating recording capsule is displayed while listening or processing; `None`
    /// falls back to what the product starts a user with.
    #[serde(default)]
    pub show_overlay: Option<bool>,
    /// Screen edge where the floating capsule appears (`bottom` or `top`); `None` falls back to
    /// what the product starts a user with.
    #[serde(default)]
    pub overlay_position: Option<String>,
    /// Whether post-recognition correction with a language model is enabled; missing from
    /// settings saved before it existed, which start turned off.
    #[serde(default)]
    pub correction_enabled: bool,
    /// System prompt for post-recognition correction; `None` in settings saved before it
    /// existed, which falls back to the product's initial prompt.
    #[serde(default)]
    pub correction_prompt: Option<String>,
    /// Selected language model catalog ID; `None` means no model is chosen.
    #[serde(default)]
    pub llm_model: Option<String>,
    /// Whether local vocabulary learning is enabled; `None` in settings saved before it existed,
    /// which falls back to the product's initial setting.
    #[serde(default)]
    pub learning_enabled: Option<bool>,
    /// Target BCP 47 language tag for translation mode; `None` means not chosen yet.
    #[serde(default)]
    pub translation_target_language: Option<String>,
    /// Selected language model catalog ID for translation mode; `None` means not chosen yet.
    #[serde(default)]
    pub translation_llm_model: Option<String>,
    /// Selected language model catalog ID for ask mode; `None` means not chosen yet.
    #[serde(default)]
    pub ask_llm_model: Option<String>,
    /// Whether the application starts in the background without showing the main window; `None`
    /// in settings saved before this field existed, falling back to the product initial value.
    #[serde(default)]
    pub start_hidden: Option<bool>,
    /// Whether the application launches automatically at OS login; `None` in settings saved before
    /// this field existed, falling back to the product initial value.
    #[serde(default)]
    pub launch_at_login: Option<bool>,
    /// Whether the menu bar / system tray icon is visible; `None` in settings saved before this
    /// field existed, falling back to the product initial value.
    #[serde(default)]
    pub show_tray_icon: Option<bool>,
}

/// `None` keeps the wait the insertion package is configured with.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SavedWaits {
    pub quiet_after_read_ms: Option<u64>,
    pub unread_timeout_ms: Option<u64>,
    pub after_failed_paste_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SavedHotkey {
    pub id: String,
    pub modifiers: Vec<String>,
    pub key: Option<String>,
    pub trigger_mode: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SavedFiller {
    pub word: String,
}

/// What the saved settings mean to the runtime.
pub(crate) struct Applied {
    pub settings: UserSettings,
    pub cloud_asrs: Vec<ModelDescriptor>,
    pub fillers: Option<FillerLists>,
    pub paste_shortcut: PasteShortcut,
    pub paste_restore_waits: PasteRestoreWaits,
    pub show_overlay: bool,
    pub overlay_position: OverlayPosition,
    pub correction_prompt: Option<String>,
    pub correction_dictionary_template: Option<String>,
    pub learning_enabled: bool,
    pub modes: Vec<ModeSetup>,
}

impl SavedDictation {
    /// What a new user who speaks `languages` starts with on the current compile-time platform.
    #[cfg(test)]
    pub(crate) fn for_new_user(
        product: &ProductConfig,
        app_initial: &crate::InitialSettings,
        languages: Vec<String>,
    ) -> AppResult<Self> {
        Self::for_new_user_on(product, app_initial, DesktopPlatform::current(), languages)
    }

    /// What a new user who speaks `languages` starts with on `platform` (for example choosing
    /// between Linux X11 and Linux Wayland initial shortcuts at runtime).
    pub(crate) fn for_new_user_on(
        product: &ProductConfig,
        app_initial: &crate::InitialSettings,
        platform: DesktopPlatform,
        languages: Vec<String>,
    ) -> AppResult<Self> {
        let settings = product
            .initial_settings
            .for_new_user_on(platform, Languages::parse(&languages.join("+"))?);
        let insert_method = settings
            .insert_method
            .ok_or_else(|| AppError::validation("the product sets no way to insert text"))?;
        let overlay_position = app_initial.overlay_position.parse::<OverlayPosition>()?;
        Ok(Self {
            languages,
            engine: None,
            local_model: None,
            cloud_asr: None,
            cloud_asr_providers: BTreeMap::new(),
            fallbacks: Vec::new(),
            fallback_engines: Vec::new(),
            model: None,
            fallback_models: Vec::new(),
            recording_source: settings
                .recording_source
                .map(|source| source.as_str().to_owned()),
            microphone: None,
            mute_other_audio_while_recording: Some(settings.mute_other_audio_while_recording),
            sound_cue_enabled: Some(settings.sound_cue_enabled),
            output_device: None,
            sound_cue_volume: settings.sound_cue_volume,
            insert_method: insert_method.as_str().to_owned(),
            paste_shortcut: settings
                .paste_shortcut
                .map(|shortcut| shortcut.as_str().to_owned()),
            output_timing: settings
                .output_timing
                .map(|timing| timing.as_str().to_owned()),
            chinese_script: settings
                .chinese_script
                .map(|script| script.as_str().to_owned()),
            paste_restore_waits: SavedWaits::default(),
            model_idle_unload_secs: settings.model_idle_unload_secs,
            history_enabled: Some(settings.history_enabled),
            history_retention_days: Some(settings.history_retention_days),
            audio_retention_days: Some(settings.audio_retention_days),
            audio_format: settings
                .audio_format
                .map(|format| format.as_str().to_owned()),
            hotkeys: settings.hotkeys.iter().map(SavedHotkey::from).collect(),
            remove_fillers: app_initial.remove_fillers,
            custom_fillers: Vec::new(),
            shortcut_shared_notice: None,
            show_overlay: Some(app_initial.show_overlay),
            overlay_position: Some(overlay_position.as_str().to_owned()),
            correction_enabled: app_initial.correction_enabled,
            correction_prompt: None,
            llm_model: app_initial.llm_model.clone(),
            learning_enabled: Some(app_initial.learning_enabled),
            translation_target_language: None,
            translation_llm_model: None,
            ask_llm_model: None,
            start_hidden: Some(app_initial.start_hidden),
            launch_at_login: Some(app_initial.launch_at_login),
            show_tray_icon: Some(app_initial.show_tray_icon),
        })
    }

    /// Fills settings added in newer releases on top of an older settings file: initial paste
    /// shortcut when absent, initial audio retention when absent, application startup/tray
    /// defaults when absent, and missing initial mode shortcuts when existing bindings do not
    /// collide with them.
    pub(crate) fn fill_missing_defaults(
        &mut self,
        product: &ProductConfig,
        platform: DesktopPlatform,
    ) {
        if self.paste_shortcut.is_none() {
            let initial = product
                .initial_settings
                .paste_shortcut
                .for_platform(platform);
            self.paste_shortcut = Some(initial.as_str().to_owned());
        }
        if self.history_enabled.is_none() {
            self.history_enabled = Some(product.initial_settings.history_enabled);
        }
        if self.history_retention_days.is_none() {
            self.history_retention_days = Some(product.initial_settings.history_retention_days);
        }
        if self.audio_retention_days.is_none() {
            self.audio_retention_days = Some(product.initial_settings.audio_retention_days);
        }
        if self.mute_other_audio_while_recording.is_none() {
            self.mute_other_audio_while_recording =
                Some(product.initial_settings.mute_other_audio_while_recording);
        }
        if self.sound_cue_enabled.is_none() {
            self.sound_cue_enabled = Some(product.initial_settings.sound_cue_enabled);
        }
        if self.sound_cue_volume.is_none() {
            self.sound_cue_volume = Some(product.initial_settings.sound_cue_volume);
        }
        if self.audio_format.is_none() {
            self.audio_format = Some(product.initial_settings.audio_format.as_str().to_owned());
        }
        let app_initial = crate::app_config().initial_settings;
        if self.start_hidden.is_none() {
            self.start_hidden = Some(app_initial.start_hidden);
        }
        if self.launch_at_login.is_none() {
            self.launch_at_login = Some(app_initial.launch_at_login);
        }
        if self.show_tray_icon.is_none() {
            self.show_tray_icon = Some(app_initial.show_tray_icon);
        }
        fill_missing_hotkeys(&mut self.hotkeys, product, platform);
    }
}

impl From<&HotkeyBinding> for SavedHotkey {
    fn from(binding: &HotkeyBinding) -> Self {
        Self {
            id: binding.id.as_str().to_owned(),
            modifiers: binding
                .modifiers
                .iter()
                .map(|modifier| modifier.as_str().to_owned())
                .collect(),
            key: binding.key.as_ref().map(KeyCode::name),
            trigger_mode: binding.trigger_mode.as_str().to_owned(),
        }
    }
}

impl SavedHotkey {
    pub(super) fn binding(&self) -> AppResult<HotkeyBinding> {
        HotkeyBinding::from_names(
            ShortcutId::new(&self.id),
            &self.modifiers,
            self.key.as_deref(),
            &self.trigger_mode,
        )
    }
}

#[cfg(test)]
#[path = "saved_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "saved_translation_tests.rs"]
mod translation_tests;

#[cfg(test)]
#[path = "saved_prompt_tests.rs"]
mod prompt_tests;

#[cfg(test)]
#[path = "saved_overlay_tests.rs"]
mod overlay_tests;

#[cfg(test)]
#[path = "saved_sound_tests.rs"]
mod sound_tests;
