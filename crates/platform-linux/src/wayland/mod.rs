//! Global shortcuts and text insertion for Linux Wayland sessions via desktop portals and
//! background data-control clipboard protocols.

#[cfg(target_os = "linux")]
mod data_control;
#[cfg(target_os = "linux")]
mod data_control_client;
#[cfg(target_os = "linux")]
mod data_control_handshake;
mod data_control_state;
mod hotkeys;
mod injector;
pub mod injector_core;
#[cfg(target_os = "linux")]
pub(crate) mod portal;
#[cfg(target_os = "linux")]
mod portal_shortcuts;
#[cfg(target_os = "linux")]
mod portal_watcher;
#[cfg(target_os = "linux")]
mod remote_desktop;
#[cfg(target_os = "linux")]
mod remote_desktop_session;
pub mod token_store;
pub mod trigger;
#[cfg(target_os = "linux")]
mod wire;

pub use data_control_state::WaylandClipboardSupport;
pub use hotkeys::WaylandHotkeySource;
pub use injector::WaylandTextInjector;
pub use injector_core::WaylandInserter;
pub use token_store::RestoreTokenStore;
pub use trigger::{PortalShortcutInfo, PortalShortcutUpdate, PortalTrigger};
