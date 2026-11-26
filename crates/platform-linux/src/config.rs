use configuration::PackageConfig;
use dictation_types::{AppError, AppResult, UserSettings};
use serde::Deserialize;
use serde_json::{Value, from_str, from_value};

pub const BUNDLED_CONFIG: &str = include_str!("../platform-linux.conf.json");

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlatformConfig {
    pub x11: X11Tuning,
    pub wayland: WaylandTuning,
    pub insertion: InsertionTuning,
    pub secrets: SecretServiceTuning,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SecretServiceTuning {
    /// How long non-interactive Secret Service D-Bus calls (connecting, opening/closing a
    /// session, querying properties, searching, reading, writing and deleting items) wait before
    /// timing out, in milliseconds.
    pub dbus_timeout_ms: u64,
    /// How long interactive Secret Service prompts (waiting for the user to unlock a collection
    /// or confirm a prompt) wait before timing out, in milliseconds.
    pub prompt_timeout_ms: u64,
}

impl SecretServiceTuning {
    pub fn validate(&self) -> AppResult<()> {
        let waits = [
            ("dbusTimeoutMs", self.dbus_timeout_ms),
            ("promptTimeoutMs", self.prompt_timeout_ms),
        ];
        for (key, ms) in waits {
            if ms == 0 {
                return Err(AppError::validation(format!(
                    "{key} must be greater than zero"
                )));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WaylandTuning {
    /// How long non-interactive desktop portal D-Bus probes, session creation, device
    /// selection and Wayland clipboard handshake wait before timing out, in milliseconds.
    pub portal_connect_timeout_ms: u64,
    /// How long interactive desktop portal requests (`BindShortcuts`, `RemoteDesktop.Start`)
    /// wait for the user to respond to a system authorization prompt, in milliseconds.
    pub portal_authorization_timeout_ms: u64,
    /// Delay between pressing/releasing `Control` and tapping `v` when pasting through the
    /// remote desktop portal, in milliseconds. Zero sends events back to back without waiting.
    pub paste_modifier_delay_ms: u64,
}

impl WaylandTuning {
    pub fn validate(&self) -> AppResult<()> {
        let waits = [
            ("portalConnectTimeoutMs", self.portal_connect_timeout_ms),
            (
                "portalAuthorizationTimeoutMs",
                self.portal_authorization_timeout_ms,
            ),
        ];
        for (key, ms) in waits {
            if ms == 0 {
                return Err(AppError::validation(format!(
                    "{key} must be greater than zero"
                )));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct X11Tuning {
    /// How long listening waits for the X11 watcher thread to finish connecting, enabling
    /// XInput2 and applying initial grabs, in milliseconds.
    pub start_timeout_ms: u64,
    /// How long a binding change waits for the X11 watcher thread to synchronize passive key
    /// and button grabs with the X server, in milliseconds.
    pub grab_sync_timeout_ms: u64,
    /// How long after the X11 injector finishes synthesizing a keycode (and syncs with the X
    /// server) the shortcut watcher keeps ignoring events for that keycode, in milliseconds.
    /// Absorbs asynchronous X11 IPC delivery and thread scheduling latency under CPU load
    /// without blocking unrelated physical keys.
    pub synthetic_key_suppression_ms: u64,
}

impl X11Tuning {
    pub fn validate(&self) -> AppResult<()> {
        let waits = [
            ("startTimeoutMs", self.start_timeout_ms),
            ("grabSyncTimeoutMs", self.grab_sync_timeout_ms),
            (
                "syntheticKeySuppressionMs",
                self.synthetic_key_suppression_ms,
            ),
        ];
        for (key, ms) in waits {
            if ms == 0 {
                return Err(AppError::validation(format!(
                    "{key} must be greater than zero"
                )));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InsertionTuning {
    /// How long after the last application asked for the pasted text the clipboard is put back.
    /// An application may ask more than once for one paste, in more than one target format.
    pub restore_quiet_after_read_ms: u64,
    /// How long after the paste keys went out the clipboard is put back when no application has
    /// asked for the text.
    pub restore_unread_timeout_ms: u64,
    /// How long the clipboard is left with the text when sending the paste keys failed.
    pub restore_after_failed_paste_ms: u64,
    /// Pause between consecutive synthetic keyboard events when rewriting pending text in place.
    /// Zero sends events back to back without waiting.
    pub replace_key_interval_ms: u64,
    /// Pause between consecutive synthetic character keystrokes during simulated typing.
    /// Zero sends events back to back without waiting.
    pub typing_key_interval_ms: u64,
    /// How long starting the X11 clipboard owner thread waits for its connection and window setup.
    pub clipboard_start_timeout_ms: u64,
    /// How long reading a clipboard selection target waits for the current owner to reply.
    pub clipboard_request_timeout_ms: u64,
    /// How long an incremental (`INCR`) clipboard transfer waits for each chunk.
    pub clipboard_incr_chunk_timeout_ms: u64,
    /// Maximum size of a single saved clipboard target format in bytes.
    pub max_restore_target_bytes: usize,
    /// Maximum combined size of all saved clipboard target formats in bytes.
    pub max_restore_total_bytes: usize,
    /// Pause after updating temporary keyboard mappings before sending XTest keys, in ms.
    pub keymap_sync_delay_ms: u64,
    /// Pause after typing with temporary keyboard mappings before restoring original mappings, in ms.
    pub keymap_restore_delay_ms: u64,
}

impl InsertionTuning {
    /// A zero restore wait puts the clipboard back before the target application handles the
    /// paste keys; zero transfer timeouts or byte limits prevent saving clipboard contents.
    pub fn validate(&self) -> AppResult<()> {
        let positive_waits = [
            ("restoreQuietAfterReadMs", self.restore_quiet_after_read_ms),
            ("restoreUnreadTimeoutMs", self.restore_unread_timeout_ms),
            (
                "restoreAfterFailedPasteMs",
                self.restore_after_failed_paste_ms,
            ),
            ("clipboardStartTimeoutMs", self.clipboard_start_timeout_ms),
            (
                "clipboardRequestTimeoutMs",
                self.clipboard_request_timeout_ms,
            ),
            (
                "clipboardIncrChunkTimeoutMs",
                self.clipboard_incr_chunk_timeout_ms,
            ),
        ];
        for (key, ms) in positive_waits {
            if ms == 0 {
                return Err(AppError::validation(format!(
                    "{key} must be greater than zero"
                )));
            }
        }
        if self.max_restore_target_bytes == 0 {
            return Err(AppError::validation(
                "maxRestoreTargetBytes must be greater than zero",
            ));
        }
        if self.max_restore_total_bytes == 0 {
            return Err(AppError::validation(
                "maxRestoreTotalBytes must be greater than zero",
            ));
        }
        if self.max_restore_total_bytes < self.max_restore_target_bytes {
            return Err(AppError::validation(
                "maxRestoreTotalBytes must be at least maxRestoreTargetBytes",
            ));
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ConfigFile {
    x11: X11File,
    wayland: WaylandFile,
    insertion: InsertionFile,
    secrets: SecretsFile,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SecretsFile {
    dbus_timeout_ms: u64,
    prompt_timeout_ms: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct X11File {
    start_timeout_ms: u64,
    grab_sync_timeout_ms: u64,
    synthetic_key_suppression_ms: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WaylandFile {
    portal_connect_timeout_ms: u64,
    portal_authorization_timeout_ms: u64,
    paste_modifier_delay_ms: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct InsertionFile {
    restore_quiet_after_read_ms: u64,
    restore_unread_timeout_ms: u64,
    restore_after_failed_paste_ms: u64,
    replace_key_interval_ms: u64,
    typing_key_interval_ms: u64,
    clipboard_start_timeout_ms: u64,
    clipboard_request_timeout_ms: u64,
    clipboard_incr_chunk_timeout_ms: u64,
    max_restore_target_bytes: usize,
    max_restore_total_bytes: usize,
    keymap_sync_delay_ms: u64,
    keymap_restore_delay_ms: u64,
}

const GROUPS: &[&str] = &["x11", "wayland", "insertion", "secrets"];

/// Refuses positional arrays so every tuning value must be named explicitly.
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
    const NAME: &'static str = "platform-linux";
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
            |err| AppError::validation(format!("the Linux configuration is not valid: {err}"));
        let value: Value = from_str(text).map_err(invalid)?;
        named_values(&value, "the Linux configuration")?;
        for group in GROUPS {
            if let Some(group_value) = value.get(group) {
                named_values(group_value, group)?;
            }
        }
        let file: ConfigFile = from_value(value).map_err(invalid)?;
        let x11 = X11Tuning {
            start_timeout_ms: file.x11.start_timeout_ms,
            grab_sync_timeout_ms: file.x11.grab_sync_timeout_ms,
            synthetic_key_suppression_ms: file.x11.synthetic_key_suppression_ms,
        };
        x11.validate().map_err(|err| {
            AppError::validation(format!(
                "the Linux configuration is not valid: x11.{}",
                err.message
            ))
        })?;
        let wayland = WaylandTuning {
            portal_connect_timeout_ms: file.wayland.portal_connect_timeout_ms,
            portal_authorization_timeout_ms: file.wayland.portal_authorization_timeout_ms,
            paste_modifier_delay_ms: file.wayland.paste_modifier_delay_ms,
        };
        wayland.validate().map_err(|err| {
            AppError::validation(format!(
                "the Linux configuration is not valid: wayland.{}",
                err.message
            ))
        })?;
        let insertion = InsertionTuning {
            restore_quiet_after_read_ms: file.insertion.restore_quiet_after_read_ms,
            restore_unread_timeout_ms: file.insertion.restore_unread_timeout_ms,
            restore_after_failed_paste_ms: file.insertion.restore_after_failed_paste_ms,
            replace_key_interval_ms: file.insertion.replace_key_interval_ms,
            typing_key_interval_ms: file.insertion.typing_key_interval_ms,
            clipboard_start_timeout_ms: file.insertion.clipboard_start_timeout_ms,
            clipboard_request_timeout_ms: file.insertion.clipboard_request_timeout_ms,
            clipboard_incr_chunk_timeout_ms: file.insertion.clipboard_incr_chunk_timeout_ms,
            max_restore_target_bytes: file.insertion.max_restore_target_bytes,
            max_restore_total_bytes: file.insertion.max_restore_total_bytes,
            keymap_sync_delay_ms: file.insertion.keymap_sync_delay_ms,
            keymap_restore_delay_ms: file.insertion.keymap_restore_delay_ms,
        };
        insertion.validate().map_err(|err| {
            AppError::validation(format!(
                "the Linux configuration is not valid: insertion.{}",
                err.message
            ))
        })?;
        let secrets = SecretServiceTuning {
            dbus_timeout_ms: file.secrets.dbus_timeout_ms,
            prompt_timeout_ms: file.secrets.prompt_timeout_ms,
        };
        secrets.validate().map_err(|err| {
            AppError::validation(format!(
                "the Linux configuration is not valid: secrets.{}",
                err.message
            ))
        })?;
        Ok(Self {
            x11,
            wayland,
            insertion,
            secrets,
        })
    }

    /// The insertion tuning for a user with `settings`: each paste wait as the user chose it,
    /// or as configured when the user has not chosen.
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
            ..configured.clone()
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
