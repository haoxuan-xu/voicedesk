//! Global shortcuts, putting text into the application in front, and the system permissions both
//! need. The matching rules and insertion steps are plain code that builds on every system.

mod clipboard_contents;
mod clock;
mod config;
mod delivery;
pub mod globe_action;
mod hotkeys;
mod input;
pub mod insertion;
mod insertion_parts;
mod insertion_wait;
mod key_capture;
pub mod keys;
mod keys_data;
mod keys_down;
mod shortcut_matcher;
mod trigger;
pub mod typing_edit;

#[cfg(target_os = "macos")]
mod app_launches;
#[cfg(target_os = "macos")]
pub mod clipboard;
#[cfg(target_os = "macos")]
mod event_tap;
#[cfg(target_os = "macos")]
mod fn_usage;
#[cfg(target_os = "macos")]
mod key_state;
#[cfg(target_os = "macos")]
mod key_watchers;
#[cfg(target_os = "macos")]
pub mod keyboard;
#[cfg(target_os = "macos")]
mod keyboard_layout;
#[cfg(target_os = "macos")]
mod keychain;
#[cfg(target_os = "macos")]
pub mod main_thread;
#[cfg(target_os = "macos")]
mod permissions;
#[cfg(target_os = "macos")]
pub mod secure_input;

pub use config::{BUNDLED_CONFIG, InsertionTuning, PlatformConfig};
pub use hotkeys::MacosHotkeySource;
pub use input::{Disposition, InputEvent, InputKind};
pub use insertion::{
    Clipboard, ClipboardContents, ClipboardSnapshot, Inserter, Keyboard, MainThread, OfferNews,
    SUPPORTED_PASTE_SHORTCUTS, SecureInput, TextOffer, validate_paste_shortcut,
};
pub use shortcut_matcher::{KeyState, ShortcutMatcher};
pub use typing_edit::{TypingEdit, typing_edit};

#[cfg(target_os = "macos")]
pub use app_launches::on_applications_changed;
#[cfg(target_os = "macos")]
pub use fn_usage::MacosFnUsage;
pub use globe_action::{FnUsage, GlobeAction};
#[cfg(target_os = "macos")]
pub use key_watchers::processes_watching_keys;
#[cfg(target_os = "macos")]
pub use keychain::MacosSecretStore;
#[cfg(target_os = "macos")]
pub use permissions::MacosPermissions;

#[cfg(target_os = "macos")]
pub type MacosTextInjector = Inserter<
    clipboard::SystemClipboard,
    keyboard::SystemKeyboard,
    secure_input::SystemSecureInput,
    main_thread::SystemMainThread,
>;

#[cfg(target_os = "macos")]
impl MacosTextInjector {
    pub fn new(
        tuning: InsertionTuning,
        paste_shortcut: dictation_types::PasteShortcut,
    ) -> dictation_types::AppResult<Self> {
        Self::with_parts(
            clipboard::SystemClipboard::general(),
            keyboard::SystemKeyboard,
            secure_input::SystemSecureInput,
            main_thread::SystemMainThread,
            tuning,
            paste_shortcut,
        )
    }
}
