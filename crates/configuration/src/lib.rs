//! Reads the product configuration: what a new user starts with, and overrides of the
//! configuration each package ships with. A package reads its own values through
//! [`PackageConfig`]; nothing here knows which packages there are.

mod file;
mod overrides;

use dictation_types::{
    AppResult, AudioFormat, HotkeyBinding, InsertMethod, Languages, OutputTiming, PasteShortcut,
    RecordingSource, UserSettings,
};

use file::Layer;

/// Desktop platforms that define their own initial shortcuts in the product configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DesktopPlatform {
    Macos,
    Windows,
    Linux,
    LinuxWayland,
}

impl DesktopPlatform {
    pub const ALL: &'static [Self] = &[Self::Macos, Self::Windows, Self::Linux, Self::LinuxWayland];

    /// The key used for this platform under `dictation.initialSettings.hotkeys`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Macos => "macos",
            Self::Windows => "windows",
            Self::Linux => "linux",
            Self::LinuxWayland => "linuxWayland",
        }
    }

    /// The desktop platform this binary was compiled for.
    pub const fn current() -> Self {
        #[cfg(target_os = "macos")]
        {
            Self::Macos
        }
        #[cfg(target_os = "windows")]
        {
            Self::Windows
        }
        #[cfg(target_os = "linux")]
        {
            Self::Linux
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        {
            compile_error!(
                "configuration only defines initial shortcuts for macOS, Windows, and Linux"
            )
        }
    }
}

/// Initial shortcuts for each desktop platform, with no fallback between platforms.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlatformHotkeys {
    pub macos: Vec<HotkeyBinding>,
    pub windows: Vec<HotkeyBinding>,
    pub linux: Vec<HotkeyBinding>,
    pub linux_wayland: Vec<HotkeyBinding>,
}

impl PlatformHotkeys {
    pub fn for_platform(&self, platform: DesktopPlatform) -> &[HotkeyBinding] {
        match platform {
            DesktopPlatform::Macos => &self.macos,
            DesktopPlatform::Windows => &self.windows,
            DesktopPlatform::Linux => &self.linux,
            DesktopPlatform::LinuxWayland => &self.linux_wayland,
        }
    }

    pub fn for_current_platform(&self) -> &[HotkeyBinding] {
        self.for_platform(DesktopPlatform::current())
    }
}

/// Initial paste shortcut for each desktop platform, with no fallback between platforms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlatformPasteShortcuts {
    pub macos: PasteShortcut,
    pub windows: PasteShortcut,
    pub linux: PasteShortcut,
    pub linux_wayland: PasteShortcut,
}

impl PlatformPasteShortcuts {
    pub const fn for_platform(&self, platform: DesktopPlatform) -> PasteShortcut {
        match platform {
            DesktopPlatform::Macos => self.macos,
            DesktopPlatform::Windows => self.windows,
            DesktopPlatform::Linux => self.linux,
            DesktopPlatform::LinuxWayland => self.linux_wayland,
        }
    }

    pub const fn for_current_platform(&self) -> PasteShortcut {
        self.for_platform(DesktopPlatform::current())
    }
}

/// What a new user's settings start with, before the user changes anything.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InitialSettings {
    /// `None` means a model is never unloaded for being idle.
    pub model_idle_unload_secs: Option<u64>,
    /// Whether completed dictations and recordings are kept in local history.
    pub history_enabled: bool,
    /// `None` means history text is kept until the user deletes it.
    pub history_retention_days: Option<u32>,
    /// `None` means recordings are kept until the user deletes them.
    pub audio_retention_days: Option<u32>,
    /// Container and encoding used when keeping recordings on disk.
    pub audio_format: AudioFormat,
    /// `None` means the length the recording package is configured with.
    pub max_recording_secs: Option<u32>,
    pub recording_source: RecordingSource,
    pub output_timing: OutputTiming,
    pub insert_method: InsertMethod,
    pub paste_shortcut: PlatformPasteShortcuts,
    pub mute_other_audio_while_recording: bool,
    pub sound_cue_enabled: bool,
    pub sound_cue_volume: u8,
    pub hotkeys: PlatformHotkeys,
}

impl InitialSettings {
    /// Settings for a new user who dictates in `languages` on the current desktop platform.
    /// The app supplies the languages; they never come from the configuration.
    pub fn for_new_user(&self, languages: Languages) -> UserSettings {
        self.for_new_user_on(DesktopPlatform::current(), languages)
    }

    /// Settings for a new user who dictates in `languages` on `platform`.
    pub fn for_new_user_on(&self, platform: DesktopPlatform, languages: Languages) -> UserSettings {
        let mut settings = UserSettings::new(languages);
        settings.model_idle_unload_secs = self.model_idle_unload_secs;
        settings.history_enabled = self.history_enabled;
        settings.history_retention_days = self.history_retention_days;
        settings.audio_retention_days = self.audio_retention_days;
        settings.audio_format = Some(self.audio_format);
        settings.max_recording_secs = self.max_recording_secs;
        settings.recording_source = Some(self.recording_source);
        settings.output_timing = Some(self.output_timing);
        settings.insert_method = Some(self.insert_method);
        settings.paste_shortcut = Some(self.paste_shortcut.for_platform(platform));
        settings.mute_other_audio_while_recording = self.mute_other_audio_while_recording;
        settings.sound_cue_enabled = self.sound_cue_enabled;
        settings.sound_cue_volume = Some(self.sound_cue_volume);
        settings.hotkeys = self.hotkeys.for_platform(platform).to_vec();
        settings
    }
}

/// A package's configuration: the file the package ships with, which the product may override
/// value by value under `dictation.overrides.<NAME>`.
pub trait PackageConfig: Sized {
    /// The package's key under `dictation.overrides`.
    const NAME: &'static str;
    /// The configuration file the package ships with.
    const BUNDLED: &'static str;
    /// Reads and checks the package's values. Missing, unknown or out-of-range values fail.
    fn from_json(text: &str) -> AppResult<Self>;
}

/// The `dictation` section of the product configuration: what a new user starts with, and
/// overrides of package configurations, kept until a package reads its own.
#[derive(Debug, Clone, PartialEq)]
pub struct ProductConfig {
    pub initial_settings: InitialSettings,
    layers: Vec<Layer>,
}

impl ProductConfig {
    /// Reads the `dictation` section of the product configuration. Missing, unknown or
    /// mistyped values fail; overrides are checked when a package reads them.
    pub fn from_json(product_config: &str) -> AppResult<Self> {
        Self::from_layers(product_config, &[])
    }

    /// Like [`from_json`](Self::from_json), with further layers shaped like the `overrides`
    /// object (such as a file on the user's machine) laid on top in order and checked the same way.
    pub fn from_layers(product_config: &str, more_overrides: &[&str]) -> AppResult<Self> {
        let (initial_settings, layers) = file::parse(product_config, more_overrides)?;
        Ok(Self {
            initial_settings,
            layers,
        })
    }

    /// The configuration package `T` ships with, with every layer's overrides of it applied
    /// in order and checked by the package.
    pub fn package<T: PackageConfig>(&self) -> AppResult<T> {
        let layers: Vec<_> = self
            .layers
            .iter()
            .filter_map(|layer| layer.packages.get(T::NAME))
            .collect();
        file::package(T::NAME, T::BUNDLED, &layers, T::from_json)
    }

    /// Refuses overrides of a package not in `known`. A package only reads its own
    /// overrides, so one under a misspelt name would otherwise be ignored without a word.
    pub fn check_package_names(&self, known: &[&str]) -> AppResult<()> {
        for layer in &self.layers {
            layer.check_names(known)?;
        }
        Ok(())
    }
}
