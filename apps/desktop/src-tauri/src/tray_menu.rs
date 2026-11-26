//! Pure data model, shortcut formatting, icon state machine, and menu layout for the system tray.

use configuration::DesktopPlatform;
use pipeline::{DictationState, PipelineEvent};
use runtime::RuntimeEvent;
use tauri::tray::{MouseButton, MouseButtonState, TrayIconEvent};

pub(crate) const TOGGLE_DICTATION: &str = "tray-toggle-dictation";
pub(crate) const TRANSLATE: &str = "tray-translate";
pub(crate) const ASK: &str = "tray-ask";
pub(crate) const TOGGLE_PAUSE_SHORTCUTS: &str = "tray-toggle-pause-shortcuts";
pub(crate) const SHOW: &str = "tray-show";
pub(crate) const SETTINGS: &str = "tray-settings";
pub(crate) const HISTORY: &str = "tray-history";
pub(crate) const OPEN_LOGS_FOLDER: &str = "tray-open-logs-folder";
pub(crate) const ABOUT: &str = "tray-about";
pub(crate) const QUIT: &str = "tray-quit";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum TrayStatus {
    #[default]
    Idle,
    Recording,
    Processing,
}

impl TrayStatus {
    /// Updates the status from a runtime event, returning the new status only when it changes.
    pub(crate) fn apply_event(&mut self, event: &RuntimeEvent) -> Option<Self> {
        let next = match event {
            RuntimeEvent::Listening(_) => Self::Recording,
            RuntimeEvent::Dictation(PipelineEvent::StateChanged { to, .. }) => match to {
                DictationState::Idle => Self::Idle,
                DictationState::Recording => Self::Recording,
                DictationState::Processing => Self::Processing,
            },
            RuntimeEvent::Dictation(
                PipelineEvent::Completed { .. }
                | PipelineEvent::Cancelled { .. }
                | PipelineEvent::Failed { .. },
            )
            | RuntimeEvent::StartFailed(_)
            | RuntimeEvent::ModelMissing
            | RuntimeEvent::ModelUnavailable(_)
            | RuntimeEvent::ModeNotReady { .. } => Self::Idle,
            _ => return None,
        };
        if next == *self {
            None
        } else {
            *self = next;
            Some(next)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TrayIconVariant {
    IdleTemplate,
    IdleColor,
    Recording,
    Processing,
}

/// Returns the icon asset and whether it should be rendered as a macOS template image.
pub(crate) fn icon_variant_for(
    status: TrayStatus,
    platform: DesktopPlatform,
) -> (TrayIconVariant, bool) {
    match (status, platform) {
        (TrayStatus::Idle, DesktopPlatform::Macos) => (TrayIconVariant::IdleTemplate, true),
        (TrayStatus::Idle, _) => (TrayIconVariant::IdleColor, false),
        (TrayStatus::Recording, _) => (TrayIconVariant::Recording, false),
        (TrayStatus::Processing, _) => (TrayIconVariant::Processing, false),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ShortcutDisplay {
    pub(crate) modifiers: Vec<String>,
    pub(crate) key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TrayShortcuts {
    pub(crate) platform: DesktopPlatform,
    pub(crate) dictate: Option<ShortcutDisplay>,
    pub(crate) translate: Option<ShortcutDisplay>,
    pub(crate) ask: Option<ShortcutDisplay>,
}

impl Default for TrayShortcuts {
    fn default() -> Self {
        Self {
            platform: DesktopPlatform::current(),
            dictate: None,
            translate: None,
            ask: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TrayMenuEntry {
    Item {
        id: &'static str,
        label: String,
        enabled: bool,
    },
    Separator,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TrayAction {
    ToggleDictation,
    StartTranslate,
    StartAsk,
    TogglePauseShortcuts,
    ShowMainWindow,
    OpenSettings,
    OpenHistory,
    OpenLogsFolder,
    OpenAbout,
    Quit,
}

fn modifier_translation_path(modifier: &str, platform: DesktopPlatform) -> String {
    if platform == DesktopPlatform::LinuxWayland {
        let unsided = match modifier {
            "left-control" | "right-control" => Some("control"),
            "left-alt" | "right-alt" => Some("alt"),
            "left-shift" | "right-shift" => Some("shift"),
            "left-meta" | "right-meta" => Some("meta"),
            _ => None,
        };
        if let Some(group) = unsided {
            return format!("settings.dictation.keysUnsided.{group}");
        }
    }
    if platform == DesktopPlatform::Macos {
        return format!("settings.dictation.keys.{modifier}");
    }
    if platform == DesktopPlatform::Linux && matches!(modifier, "left-meta" | "right-meta") {
        return format!("settings.dictation.keysOnLinux.{modifier}");
    }
    format!("settings.dictation.keysByName.{modifier}")
}

fn format_main_key(key: &str, lookup_path: &impl Fn(&str) -> Option<&'static str>) -> String {
    let lower = key.to_ascii_lowercase();
    let named_path = format!("settings.dictation.namedKeys.{lower}");
    if let Some(named) = lookup_path(&named_path) {
        return named.to_owned();
    }
    if key.chars().count() == 1
        || (lower.starts_with('f')
            && lower.len() > 1
            && lower[1..].chars().all(|ch| ch.is_ascii_digit()))
    {
        key.to_ascii_uppercase()
    } else {
        key.to_owned()
    }
}

/// Formats a saved shortcut chord in the active app language and platform keyboard naming.
pub(crate) fn format_shortcut(
    shortcut: &ShortcutDisplay,
    platform: DesktopPlatform,
    lookup_path: impl Fn(&str) -> Option<&'static str>,
) -> Option<String> {
    let mut parts =
        Vec::with_capacity(shortcut.modifiers.len() + usize::from(shortcut.key.is_some()));
    for modifier in &shortcut.modifiers {
        let path = modifier_translation_path(modifier, platform);
        let label = lookup_path(&path).unwrap_or(modifier.as_str());
        parts.push(label.to_owned());
    }
    if let Some(key) = shortcut
        .key
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        parts.push(format_main_key(key, &lookup_path));
    }
    (!parts.is_empty()).then(|| parts.join(" + "))
}

fn label_with_optional_shortcut(
    base_key: &str,
    with_shortcut_key: &str,
    shortcut: Option<&ShortcutDisplay>,
    platform: DesktopPlatform,
    translate: &impl Fn(&str, &[(&str, &str)]) -> String,
    lookup_path: &impl Fn(&str) -> Option<&'static str>,
) -> String {
    match shortcut.and_then(|binding| format_shortcut(binding, platform, lookup_path)) {
        Some(formatted) => translate(with_shortcut_key, &[("shortcut", formatted.as_str())]),
        None => translate(base_key, &[]),
    }
}

pub(crate) fn menu_entries_with(
    app_name: &str,
    status: TrayStatus,
    shortcuts_paused: bool,
    shortcuts: &TrayShortcuts,
    translate: impl Fn(&str, &[(&str, &str)]) -> String,
    lookup_path: impl Fn(&str) -> Option<&'static str>,
) -> Vec<TrayMenuEntry> {
    let named = [("name", app_name)];
    let (dictation_label, dictation_enabled) = match status {
        TrayStatus::Idle => (
            label_with_optional_shortcut(
                "tray.startDictation",
                "tray.startDictationWithShortcut",
                shortcuts.dictate.as_ref(),
                shortcuts.platform,
                &translate,
                &lookup_path,
            ),
            true,
        ),
        TrayStatus::Recording => (
            label_with_optional_shortcut(
                "tray.stopDictation",
                "tray.stopDictationWithShortcut",
                shortcuts.dictate.as_ref(),
                shortcuts.platform,
                &translate,
                &lookup_path,
            ),
            true,
        ),
        TrayStatus::Processing => (translate("tray.processing", &[]), false),
    };
    let can_start_mode = status == TrayStatus::Idle;
    let translate_label = label_with_optional_shortcut(
        "tray.translate",
        "tray.translateWithShortcut",
        shortcuts.translate.as_ref(),
        shortcuts.platform,
        &translate,
        &lookup_path,
    );
    let ask_label = label_with_optional_shortcut(
        "tray.ask",
        "tray.askWithShortcut",
        shortcuts.ask.as_ref(),
        shortcuts.platform,
        &translate,
        &lookup_path,
    );
    let pause_label = if shortcuts_paused {
        translate("tray.resumeShortcuts", &[])
    } else {
        translate("tray.pauseShortcuts", &[])
    };

    vec![
        TrayMenuEntry::Item {
            id: TOGGLE_DICTATION,
            label: dictation_label,
            enabled: dictation_enabled,
        },
        TrayMenuEntry::Item {
            id: TRANSLATE,
            label: translate_label,
            enabled: can_start_mode,
        },
        TrayMenuEntry::Item {
            id: ASK,
            label: ask_label,
            enabled: can_start_mode,
        },
        TrayMenuEntry::Separator,
        TrayMenuEntry::Item {
            id: TOGGLE_PAUSE_SHORTCUTS,
            label: pause_label,
            enabled: true,
        },
        TrayMenuEntry::Separator,
        TrayMenuEntry::Item {
            id: SHOW,
            label: translate("tray.show", &[]),
            enabled: true,
        },
        TrayMenuEntry::Item {
            id: SETTINGS,
            label: translate("tray.settings", &[]),
            enabled: true,
        },
        TrayMenuEntry::Item {
            id: HISTORY,
            label: translate("tray.history", &[]),
            enabled: true,
        },
        TrayMenuEntry::Separator,
        TrayMenuEntry::Item {
            id: OPEN_LOGS_FOLDER,
            label: translate("tray.openLogsFolder", &[]),
            enabled: true,
        },
        TrayMenuEntry::Item {
            id: ABOUT,
            label: translate("tray.about", &named),
            enabled: true,
        },
        TrayMenuEntry::Separator,
        TrayMenuEntry::Item {
            id: QUIT,
            label: translate("tray.quit", &named),
            enabled: true,
        },
    ]
}

pub(crate) fn tooltip_with(
    app_name: &str,
    status: TrayStatus,
    shortcuts_paused: bool,
    translate: impl Fn(&str, &[(&str, &str)]) -> String,
) -> String {
    let named = [("name", app_name)];
    match status {
        TrayStatus::Recording => translate("tray.tooltipListening", &named),
        TrayStatus::Processing => translate("tray.tooltipProcessing", &named),
        TrayStatus::Idle if shortcuts_paused => translate("tray.tooltipPaused", &named),
        TrayStatus::Idle => app_name.to_owned(),
    }
}

pub(crate) fn action_for_menu_id(id: &str) -> Option<TrayAction> {
    match id {
        TOGGLE_DICTATION => Some(TrayAction::ToggleDictation),
        TRANSLATE => Some(TrayAction::StartTranslate),
        ASK => Some(TrayAction::StartAsk),
        TOGGLE_PAUSE_SHORTCUTS => Some(TrayAction::TogglePauseShortcuts),
        SHOW => Some(TrayAction::ShowMainWindow),
        SETTINGS => Some(TrayAction::OpenSettings),
        HISTORY => Some(TrayAction::OpenHistory),
        OPEN_LOGS_FOLDER => Some(TrayAction::OpenLogsFolder),
        ABOUT => Some(TrayAction::OpenAbout),
        QUIT => Some(TrayAction::Quit),
        _ => None,
    }
}

pub(crate) fn show_menu_on_left_click_for(platform: DesktopPlatform) -> bool {
    platform == DesktopPlatform::Macos
}

pub(crate) fn action_for_tray_event_on(
    event: &TrayIconEvent,
    platform: DesktopPlatform,
) -> Option<TrayAction> {
    if show_menu_on_left_click_for(platform) {
        return None;
    }
    match event {
        TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            ..
        } => Some(TrayAction::ShowMainWindow),
        _ => None,
    }
}

#[cfg(test)]
#[path = "tray_menu_tests.rs"]
mod tests;
