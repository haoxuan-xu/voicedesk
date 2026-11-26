use dictation_types::{
    AppError, AppResult, AudioFormat, HotkeyBinding, InsertMethod, OutputTiming, PasteShortcut,
    RecordingSource, ShortcutId, validate_sound_cue_volume,
};
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value, from_str, from_value};

use crate::overrides::{Strict, apply};
use crate::{DesktopPlatform, InitialSettings, PlatformHotkeys, PlatformPasteShortcuts};

#[derive(Deserialize)]
struct ProductFile {
    dictation: Strict,
}

/// One object of overrides of single values in the configuration a package ships with, by
/// package name. A package that is not named runs with its own values.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Layer {
    /// Where the layer was written, for error messages.
    place: String,
    pub(crate) packages: Map<String, Value>,
}

impl Layer {
    fn new(place: String, overrides: Value) -> AppResult<Self> {
        let Value::Object(object) = overrides else {
            return Err(AppError::validation(format!(
                "{place} must be an object with a package name for every override"
            )));
        };
        let mut packages = Map::new();
        for (name, value) in object {
            match value {
                Value::Null => {}
                Value::Object(_) => {
                    packages.insert(name, value);
                }
                _ => {
                    return Err(AppError::validation(format!(
                        "{place}.{name} must be an object"
                    )));
                }
            }
        }
        Ok(Self { place, packages })
    }

    pub(crate) fn check_names(&self, known: &[&str]) -> AppResult<()> {
        match self
            .packages
            .keys()
            .find(|name| !known.contains(&name.as_str()))
        {
            Some(name) => Err(AppError::validation(format!(
                "{}.{name} overrides a package there is none of",
                self.place
            ))),
            None => Ok(()),
        }
    }
}

/// Reads a value that has to be written out, even when it is `null`.
fn nullable<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    Option::<T>::deserialize(deserializer)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct InitialSettingsFile {
    #[serde(deserialize_with = "nullable")]
    model_idle_unload_secs: Option<u64>,
    history_enabled: bool,
    #[serde(deserialize_with = "nullable")]
    history_retention_days: Option<u32>,
    #[serde(deserialize_with = "nullable")]
    audio_retention_days: Option<u32>,
    audio_format: String,
    #[serde(deserialize_with = "nullable")]
    max_recording_secs: Option<u32>,
    recording_source: String,
    output_timing: String,
    insert_method: String,
    paste_shortcut: PlatformPasteShortcutsFile,
    mute_other_audio_while_recording: bool,
    sound_cue_enabled: bool,
    sound_cue_volume: u8,
    hotkeys: PlatformHotkeysFile,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PlatformPasteShortcutsFile {
    macos: Option<String>,
    windows: Option<String>,
    linux: Option<String>,
    linux_wayland: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PlatformHotkeysFile {
    macos: Option<Vec<HotkeyFile>>,
    windows: Option<Vec<HotkeyFile>>,
    linux: Option<Vec<HotkeyFile>>,
    linux_wayland: Option<Vec<HotkeyFile>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct HotkeyFile {
    id: String,
    modifiers: Vec<String>,
    #[serde(deserialize_with = "nullable")]
    key: Option<String>,
    trigger_mode: String,
}

fn hotkey(file: HotkeyFile) -> AppResult<HotkeyBinding> {
    HotkeyBinding::from_names(
        ShortcutId::new(file.id),
        &file.modifiers,
        file.key.as_deref(),
        &file.trigger_mode,
    )
}

fn parse_platform_hotkeys(
    platform: DesktopPlatform,
    entries: Option<Vec<HotkeyFile>>,
) -> AppResult<Vec<HotkeyBinding>> {
    let name = platform.as_str();
    let Some(entries) = entries else {
        return Err(AppError::validation(format!(
            "hotkeys.{name}: missing initial shortcuts for platform '{name}'"
        )));
    };
    if entries.is_empty() {
        return Err(AppError::validation(format!(
            "hotkeys.{name}: must define at least one initial shortcut for platform '{name}'"
        )));
    }
    entries
        .into_iter()
        .enumerate()
        .map(|(index, file)| {
            hotkey(file).map_err(|err| at(&format!("hotkeys.{name}[{index}]"), err))
        })
        .collect()
}

fn parse_platform_paste_shortcut(
    platform: DesktopPlatform,
    value: Option<String>,
) -> AppResult<PasteShortcut> {
    let name = platform.as_str();
    let Some(value) = value else {
        return Err(AppError::validation(format!(
            "pasteShortcut.{name}: missing initial paste shortcut for platform '{name}'"
        )));
    };
    value
        .parse::<PasteShortcut>()
        .map_err(|err| at(&format!("pasteShortcut.{name}"), err))
}

fn platform_paste_shortcuts(file: PlatformPasteShortcutsFile) -> AppResult<PlatformPasteShortcuts> {
    Ok(PlatformPasteShortcuts {
        macos: parse_platform_paste_shortcut(DesktopPlatform::Macos, file.macos)?,
        windows: parse_platform_paste_shortcut(DesktopPlatform::Windows, file.windows)?,
        linux: parse_platform_paste_shortcut(DesktopPlatform::Linux, file.linux)?,
        linux_wayland: parse_platform_paste_shortcut(
            DesktopPlatform::LinuxWayland,
            file.linux_wayland,
        )?,
    })
}

fn platform_hotkeys(file: PlatformHotkeysFile) -> AppResult<PlatformHotkeys> {
    Ok(PlatformHotkeys {
        macos: parse_platform_hotkeys(DesktopPlatform::Macos, file.macos)?,
        windows: parse_platform_hotkeys(DesktopPlatform::Windows, file.windows)?,
        linux: parse_platform_hotkeys(DesktopPlatform::Linux, file.linux)?,
        linux_wayland: parse_platform_hotkeys(DesktopPlatform::LinuxWayland, file.linux_wayland)?,
    })
}

/// `err` with the place in the product file it is about named in front.
fn at(place: &str, err: AppError) -> AppError {
    AppError::new(err.kind, format!("{place}: {}", err.message))
}

/// Reads one package's configuration with its overrides applied. Errors name the overrides
/// when there are any, and the package's own file otherwise.
pub(crate) fn package<T>(
    name: &str,
    bundled: &str,
    layers: &[&Value],
    read: impl FnOnce(&str) -> AppResult<T>,
) -> AppResult<T> {
    let place = if layers.is_empty() {
        format!("the configuration the {name} package ships with")
    } else {
        format!("dictation.overrides.{name}")
    };
    let text = apply(name, bundled, layers)?;
    read(&text).map_err(|err| at(&place, err))
}

fn initial_settings(file: InitialSettingsFile) -> AppResult<InitialSettings> {
    for (key, is_zero) in [
        (
            "modelIdleUnloadSecs",
            file.model_idle_unload_secs == Some(0),
        ),
        (
            "historyRetentionDays",
            file.history_retention_days == Some(0),
        ),
        ("audioRetentionDays", file.audio_retention_days == Some(0)),
        ("maxRecordingSecs", file.max_recording_secs == Some(0)),
    ] {
        if is_zero {
            return Err(AppError::validation(format!(
                "{key} must be above 0, or null to leave it open"
            )));
        }
    }
    validate_sound_cue_volume(file.sound_cue_volume)?;
    let paste_shortcut = platform_paste_shortcuts(file.paste_shortcut)?;
    let hotkeys = platform_hotkeys(file.hotkeys)?;
    Ok(InitialSettings {
        model_idle_unload_secs: file.model_idle_unload_secs,
        history_enabled: file.history_enabled,
        history_retention_days: file.history_retention_days,
        audio_retention_days: file.audio_retention_days,
        audio_format: file.audio_format.parse::<AudioFormat>()?,
        max_recording_secs: file.max_recording_secs,
        recording_source: file.recording_source.parse::<RecordingSource>()?,
        output_timing: file.output_timing.parse::<OutputTiming>()?,
        insert_method: file.insert_method.parse::<InsertMethod>()?,
        paste_shortcut,
        mute_other_audio_while_recording: file.mute_other_audio_while_recording,
        sound_cue_enabled: file.sound_cue_enabled,
        sound_cue_volume: file.sound_cue_volume,
        hotkeys,
    })
}

fn initial_settings_from_value(value: Value) -> AppResult<InitialSettings> {
    if !value.is_object() {
        return Err(AppError::validation(
            "dictation.initialSettings must be an object",
        ));
    }
    let file: InitialSettingsFile = from_value(value).map_err(|err| {
        at(
            "dictation.initialSettings",
            AppError::validation(err.to_string()),
        )
    })?;
    initial_settings(file).map_err(|err| at("dictation.initialSettings", err))
}

fn split_dictation(dictation: Value) -> AppResult<(Value, Value)> {
    let Value::Object(mut object) = dictation else {
        return Err(AppError::validation(
            "the dictation section of the product configuration must be an object",
        ));
    };
    if let Some(unknown) = object
        .keys()
        .find(|key| key.as_str() != "initialSettings" && key.as_str() != "overrides")
    {
        return Err(AppError::validation(format!(
            "the dictation section of the product configuration does not have a '{unknown}' field"
        )));
    }
    let initial = object.remove("initialSettings").ok_or_else(|| {
        AppError::validation(
            "the dictation section of the product configuration is missing 'initialSettings'",
        )
    })?;
    let overrides = object.remove("overrides").ok_or_else(|| {
        AppError::validation(
            "the dictation section of the product configuration is missing 'overrides'",
        )
    })?;
    Ok((initial, overrides))
}

pub(crate) fn parse(
    product_config: &str,
    more_overrides: &[&str],
) -> AppResult<(InitialSettings, Vec<Layer>)> {
    let invalid = |err| {
        AppError::validation(format!(
            "the dictation section of the product configuration is not valid: {err}"
        ))
    };
    let file: ProductFile = from_str(product_config).map_err(invalid)?;
    let (initial_value, overrides_value) = split_dictation(file.dictation.0)?;
    let mut layers = vec![Layer::new(
        "dictation.overrides".to_owned(),
        overrides_value,
    )?];
    for (position, text) in more_overrides.iter().enumerate() {
        let place = format!("the additional overrides (number {})", position + 1);
        let invalid = |err| AppError::validation(format!("{place} are not valid: {err}"));
        let overrides = from_str::<Strict>(text).map_err(invalid)?;
        layers.push(Layer::new(place, overrides.0)?);
    }
    let initial_settings = initial_settings_from_value(initial_value)?;
    Ok((initial_settings, layers))
}
