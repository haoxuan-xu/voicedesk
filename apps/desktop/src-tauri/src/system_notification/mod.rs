//! Dispatches desktop system notifications through Tauri's official notification plugin when the
//! floating status capsule is turned off, so dictation failures and actionable notices still reach
//! the user even if the main window is closed or hidden in the background.

use tauri::AppHandle;
use tauri_plugin_notification::NotificationExt;

pub(crate) const APP_NAME: &str = "VoiceDeck";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NotificationMessage {
    pub(crate) title: String,
    pub(crate) body: String,
}

impl NotificationMessage {
    pub(crate) fn new(title: impl Into<String>, body: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            body: body.into(),
        }
    }

    pub(super) fn normalized(self) -> Option<Self> {
        let title = self.title.trim();
        let body = self.body.trim();
        if title.is_empty() && body.is_empty() {
            return None;
        }
        Some(Self {
            title: if title.is_empty() {
                APP_NAME.to_owned()
            } else {
                title.to_owned()
            },
            body: body.to_owned(),
        })
    }
}

/// Sends a desktop notification via `tauri-plugin-notification`, logging any preparation error
/// without interrupting dictation.
pub(crate) fn send(app: &AppHandle, message: NotificationMessage) {
    let Some(message) = message.normalized() else {
        return;
    };
    if let Err(error) = app
        .notification()
        .builder()
        .title(message.title)
        .body(message.body)
        .show()
    {
        log::warn!(
            target: "voicedeck::notification",
            "Could not deliver system notification: {error}"
        );
    }
}

#[cfg(test)]
mod tests;
