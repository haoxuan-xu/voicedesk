use configuration::PackageConfig;
use dictation_types::{AppError, AppResult, UserSettings};
use serde::Deserialize;
use serde_json::{Value, from_str, from_value};

pub const BUNDLED_CONFIG: &str = include_str!("../platform-windows.conf.json");

/// Minimum UTF-16 code units in a single typed batch so a surrogate pair is never split.
const MIN_TYPING_CHUNK_CODE_UNITS: usize = 2;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlatformConfig {
    pub hotkeys: HotkeyTuning,
    pub insertion: InsertionTuning,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HotkeyTuning {
    /// Interval between checks for a silently removed low-level hook, in milliseconds.
    pub hook_health_check_interval_ms: u64,
    /// How long a hook may stay silent during active user input before sending a self-swallowed
    /// liveness probe, in milliseconds.
    pub hook_silent_before_probe_ms: u64,
    /// How long to wait for a liveness probe to pass through the hook before counting it as
    /// missed, in milliseconds.
    pub hook_probe_timeout_ms: u64,
    /// Consecutive missed liveness probes required before reporting `WatchingStopped`.
    pub hook_missed_probes_before_stopped: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InsertionTuning {
    /// How long after the last delayed-rendering request the clipboard is restored, in
    /// milliseconds.
    pub restore_quiet_after_read_ms: u64,
    /// Maximum wait after paste keys are sent before restoring an unread clipboard, in
    /// milliseconds.
    pub restore_unread_timeout_ms: u64,
    /// How long the clipboard keeps the text after sending paste keys fails, in milliseconds.
    pub restore_after_failed_paste_ms: u64,
    /// Pause between consecutive synthetic keyboard events when rewriting pending text in place,
    /// in milliseconds. Zero sends events back to back.
    pub replace_key_interval_ms: u64,
    /// Total attempts when opening the Windows clipboard while another window briefly holds it.
    pub clipboard_open_attempts: u32,
    /// Delay between consecutive `OpenClipboard` retries, in milliseconds.
    pub clipboard_open_retry_interval_ms: u64,
    /// Maximum wait when reading a clipboard snapshot before treating the clipboard as
    /// unreadable and falling back to copy-only, in milliseconds.
    pub clipboard_read_timeout_ms: u64,
    /// Maximum wait for a timed-out snapshot thread to release the Windows clipboard while
    /// attempting the copy-only fallback, in milliseconds.
    pub clipboard_timeout_copy_wait_ms: u64,
    /// Maximum UTF-16 code units sent in a single `SendInput` batch while typing.
    pub typing_chunk_code_units: usize,
}

impl HotkeyTuning {
    pub fn validate(&self) -> AppResult<()> {
        let positive = [
            (
                "hookHealthCheckIntervalMs",
                self.hook_health_check_interval_ms,
            ),
            ("hookSilentBeforeProbeMs", self.hook_silent_before_probe_ms),
            ("hookProbeTimeoutMs", self.hook_probe_timeout_ms),
            (
                "hookMissedProbesBeforeStopped",
                u64::from(self.hook_missed_probes_before_stopped),
            ),
        ];
        for (key, value) in positive {
            if value == 0 {
                return Err(AppError::validation(format!(
                    "{key} must be greater than zero"
                )));
            }
        }
        Ok(())
    }
}

impl InsertionTuning {
    /// Zero restore waits would overwrite the clipboard before the target window processes Ctrl+V.
    pub fn validate(&self) -> AppResult<()> {
        let positive = [
            ("restoreQuietAfterReadMs", self.restore_quiet_after_read_ms),
            ("restoreUnreadTimeoutMs", self.restore_unread_timeout_ms),
            (
                "restoreAfterFailedPasteMs",
                self.restore_after_failed_paste_ms,
            ),
            (
                "clipboardOpenAttempts",
                u64::from(self.clipboard_open_attempts),
            ),
            ("clipboardReadTimeoutMs", self.clipboard_read_timeout_ms),
            (
                "clipboardTimeoutCopyWaitMs",
                self.clipboard_timeout_copy_wait_ms,
            ),
        ];
        for (key, value) in positive {
            if value == 0 {
                return Err(AppError::validation(format!(
                    "{key} must be greater than zero"
                )));
            }
        }
        if self.typing_chunk_code_units < MIN_TYPING_CHUNK_CODE_UNITS {
            return Err(AppError::validation(
                "typingChunkCodeUnits must be at least 2",
            ));
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ConfigFile {
    hotkeys: HotkeysFile,
    insertion: InsertionFile,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct HotkeysFile {
    hook_health_check_interval_ms: u64,
    hook_silent_before_probe_ms: u64,
    hook_probe_timeout_ms: u64,
    hook_missed_probes_before_stopped: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct InsertionFile {
    restore_quiet_after_read_ms: u64,
    restore_unread_timeout_ms: u64,
    restore_after_failed_paste_ms: u64,
    replace_key_interval_ms: u64,
    clipboard_open_attempts: u32,
    clipboard_open_retry_interval_ms: u64,
    clipboard_read_timeout_ms: u64,
    clipboard_timeout_copy_wait_ms: u64,
    typing_chunk_code_units: usize,
}

const GROUPS: &[&str] = &["hotkeys", "insertion"];

fn named_values(value: &Value, what: &str) -> AppResult<()> {
    if value.is_object() {
        Ok(())
    } else {
        Err(AppError::validation(format!(
            "{what} must be an object with a name for every value"
        )))
    }
}

impl PackageConfig for PlatformConfig {
    const NAME: &'static str = "platform-windows";
    const BUNDLED: &'static str = BUNDLED_CONFIG;

    fn from_json(text: &str) -> AppResult<Self> {
        Self::from_json(text)
    }
}

impl PlatformConfig {
    pub fn bundled() -> AppResult<Self> {
        Self::from_json(BUNDLED_CONFIG)
    }

    pub fn from_json(text: &str) -> AppResult<Self> {
        let invalid =
            |err| AppError::validation(format!("the Windows configuration is not valid: {err}"));
        let value: Value = from_str(text).map_err(invalid)?;
        named_values(&value, "the Windows configuration")?;
        for group in GROUPS {
            if let Some(group_value) = value.get(group) {
                named_values(group_value, group)?;
            }
        }
        let file: ConfigFile = from_value(value).map_err(invalid)?;
        let hotkeys = HotkeyTuning {
            hook_health_check_interval_ms: file.hotkeys.hook_health_check_interval_ms,
            hook_silent_before_probe_ms: file.hotkeys.hook_silent_before_probe_ms,
            hook_probe_timeout_ms: file.hotkeys.hook_probe_timeout_ms,
            hook_missed_probes_before_stopped: file.hotkeys.hook_missed_probes_before_stopped,
        };
        hotkeys.validate().map_err(|err| {
            AppError::validation(format!(
                "the Windows configuration is not valid: hotkeys.{}",
                err.message
            ))
        })?;
        let insertion = InsertionTuning {
            restore_quiet_after_read_ms: file.insertion.restore_quiet_after_read_ms,
            restore_unread_timeout_ms: file.insertion.restore_unread_timeout_ms,
            restore_after_failed_paste_ms: file.insertion.restore_after_failed_paste_ms,
            replace_key_interval_ms: file.insertion.replace_key_interval_ms,
            clipboard_open_attempts: file.insertion.clipboard_open_attempts,
            clipboard_open_retry_interval_ms: file.insertion.clipboard_open_retry_interval_ms,
            clipboard_read_timeout_ms: file.insertion.clipboard_read_timeout_ms,
            clipboard_timeout_copy_wait_ms: file.insertion.clipboard_timeout_copy_wait_ms,
            typing_chunk_code_units: file.insertion.typing_chunk_code_units,
        };
        insertion.validate().map_err(|err| {
            AppError::validation(format!(
                "the Windows configuration is not valid: insertion.{}",
                err.message
            ))
        })?;
        Ok(Self { hotkeys, insertion })
    }

    /// Insertion tuning for a user with `settings`, replacing configured waits with any explicit
    /// user overrides.
    pub fn insertion_for(&self, settings: &UserSettings) -> AppResult<InsertionTuning> {
        let chosen = settings.paste_restore_waits;
        let configured = &self.insertion;
        let tuning = InsertionTuning {
            restore_quiet_after_read_ms: chosen
                .quiet_after_read_ms
                .unwrap_or(configured.restore_quiet_after_read_ms),
            restore_unread_timeout_ms: chosen
                .unread_timeout_ms
                .unwrap_or(configured.restore_unread_timeout_ms),
            restore_after_failed_paste_ms: chosen
                .after_failed_paste_ms
                .unwrap_or(configured.restore_after_failed_paste_ms),
            replace_key_interval_ms: configured.replace_key_interval_ms,
            clipboard_open_attempts: configured.clipboard_open_attempts,
            clipboard_open_retry_interval_ms: configured.clipboard_open_retry_interval_ms,
            clipboard_read_timeout_ms: configured.clipboard_read_timeout_ms,
            clipboard_timeout_copy_wait_ms: configured.clipboard_timeout_copy_wait_ms,
            typing_chunk_code_units: configured.typing_chunk_code_units,
        };
        tuning.validate().map_err(|err| {
            AppError::validation(format!(
                "the chosen paste waits cannot be used: {}",
                err.message
            ))
        })?;
        Ok(tuning)
    }
}
