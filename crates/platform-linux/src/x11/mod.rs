//! Global shortcuts and text insertion for Linux X11 sessions.

#[cfg(target_os = "linux")]
mod atoms;
#[cfg(target_os = "linux")]
mod clipboard;
#[cfg(target_os = "linux")]
mod clipboard_incr;
#[cfg(target_os = "linux")]
mod clipboard_read;
#[cfg(target_os = "linux")]
mod clipboard_serve;
#[cfg(target_os = "linux")]
mod connection;
pub mod foreground;
pub mod grabs;
mod hotkeys;
mod injector;
mod input;
mod key_capture;
#[cfg(target_os = "linux")]
mod key_state;
#[cfg(target_os = "linux")]
mod keyboard;
pub mod keymap;
pub mod keys;
mod keys_data;
mod keys_down;
pub mod modifier_guard;
mod paste;
mod shortcut_matcher;
pub mod suppression;
mod trigger;
#[cfg(target_os = "linux")]
mod watcher;
#[cfg(target_os = "linux")]
mod x11_grabs;

pub use grabs::{ButtonGrab, GrabDiff, GrabPlan, KeyGrab, ModifierMap};
pub use hotkeys::X11HotkeySource;
pub use injector::X11TextInjector;
pub use input::{Disposition, InputEvent, InputKind};
pub use shortcut_matcher::{KeyState, ShortcutMatcher};
pub use suppression::{KeyDirection, SyntheticKeyGuard, SyntheticKeySuppression};
