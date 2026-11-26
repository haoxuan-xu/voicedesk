//! Linux platform integration, organized by display server (`x11` and `wayland`). Shortcut
//! matching, grab planning, insertion coordination, clipboard classification, keymap planning
//! and session detection are plain code that builds and runs tests on every system.

mod clipboard_contents;
mod clock;
mod config;
mod delivery;
pub mod insertion;
mod insertion_parts;
mod insertion_wait;
pub mod keysym;
pub mod permissions;
pub mod secrets;
#[cfg(target_os = "linux")]
mod secrets_dbus;
#[cfg(target_os = "linux")]
mod secrets_wire;
pub mod session;
pub mod typing_edit;
pub mod wayland;
pub mod x11;

pub use config::{
    BUNDLED_CONFIG, InsertionTuning, PlatformConfig, SecretServiceTuning, WaylandTuning, X11Tuning,
};
pub use insertion::{
    Clipboard, ClipboardContents, ClipboardEntry, ClipboardSnapshot, FORMAT_BYTES, FORMAT_U16,
    FORMAT_U32, Inserter, Keyboard, KeyboardGrabProbe, OfferNews, OwnershipToken,
    SUPPORTED_PASTE_SHORTCUTS, TargetKind, TextOffer, WaitStep, classify_target, encode_latin1,
    is_offered_text_target, wait_step,
};
pub use keysym::{PasteKeysymChord, paste_keysym_chord};
pub use permissions::LinuxPermissions;
pub use secrets::{
    ATTR_KEY, ATTR_SERVICE, DEFAULT_COLLECTION_PATH, LinuxSecretStore, NO_PROMPT_PATH,
    PLAIN_SESSION_ALGORITHM, SECRET_CONTENT_TYPE, SECRET_SERVICE_DESTINATION, SECRET_SERVICE_PATH,
    SecretBackend, SecretServiceStore, decode_secret_bytes, is_prompt_required, item_attributes,
    item_label, validate_key, validate_service,
};
pub use session::{DisplayServer, current_display_server, detect_display_server};
pub use typing_edit::{TypingEdit, typing_edit};
pub use wayland::{
    PortalShortcutInfo, RestoreTokenStore, WaylandClipboardSupport, WaylandHotkeySource,
    WaylandInserter, WaylandTextInjector,
};
pub use x11::{X11HotkeySource, X11TextInjector};
