//! Wayland [`TextInjector`] entry point combining `org.freedesktop.portal.RemoteDesktop`
//! keyboard synthesis with optional `ext-data-control-v1` / `zwlr-data-control-manager-v1`
//! background clipboard support.

use std::path::PathBuf;

use dictation_api::TextInjector;
use dictation_types::{
    AppError, AppResult, InjectionWarning, InsertMethod, InsertOutcome, PasteShortcut,
};

use crate::config::{InsertionTuning, PlatformConfig, WaylandTuning};
use crate::wayland::data_control_state::WaylandClipboardSupport;
use crate::wayland::token_store::RestoreTokenStore;

#[cfg(target_os = "linux")]
use std::sync::{Arc, Mutex, PoisonError};
#[cfg(target_os = "linux")]
use std::time::Duration;

#[cfg(target_os = "linux")]
use crate::session::{DisplayServer, current_display_server};
#[cfg(target_os = "linux")]
use crate::wayland::data_control::WaylandDataControlClipboard;
#[cfg(target_os = "linux")]
use crate::wayland::injector_core::WaylandInserter;
#[cfg(target_os = "linux")]
use crate::wayland::portal::PortalEndpoint;
#[cfg(target_os = "linux")]
use crate::wayland::remote_desktop::{
    ForegroundIsSelf, RemoteDesktopKeyboard, probe_remote_desktop,
};

/// Inserts text and edits pending live text on Linux Wayland sessions.
///
/// Outside a Wayland session, on non-Linux systems, or when `org.freedesktop.portal.RemoteDesktop`
/// is unavailable (or does not advertise keyboard input), construction returns
/// [`dictation_types::ErrorKind::Unsupported`].
///
/// Construction never triggers a portal authorization dialog; the RemoteDesktop session is
/// established lazily on the first keystroke and persists its restore token to the caller-provided
/// `restore_token_path` when given.
pub struct WaylandTextInjector {
    #[cfg(target_os = "linux")]
    inserter: WaylandInserter<WaylandDataControlClipboard, RemoteDesktopKeyboard>,
    #[cfg(target_os = "linux")]
    shared_tuning: Arc<Mutex<InsertionTuning>>,
    #[cfg(target_os = "linux")]
    foreground_is_self: Arc<Mutex<Option<ForegroundIsSelf>>>,
    #[cfg(not(target_os = "linux"))]
    _unconstructible: (),
}

impl WaylandTextInjector {
    /// Creates a Wayland text injector using the bundled package configuration.
    ///
    /// `restore_token_path` is provided by the caller to load and save the RemoteDesktop restore
    /// token; passing `None` avoids writing any token file.
    pub fn new(
        paste_shortcut: PasteShortcut,
        restore_token_path: Option<PathBuf>,
    ) -> AppResult<Self> {
        let config = PlatformConfig::bundled()?;
        Self::with_tuning(
            config.insertion,
            config.wayland,
            paste_shortcut,
            restore_token_path,
        )
    }

    pub fn with_tuning(
        insertion: InsertionTuning,
        wayland: WaylandTuning,
        paste_shortcut: PasteShortcut,
        restore_token_path: Option<PathBuf>,
    ) -> AppResult<Self> {
        insertion.validate()?;
        wayland.validate()?;
        let token_store = RestoreTokenStore::new(restore_token_path)?;
        #[cfg(target_os = "linux")]
        {
            match current_display_server() {
                DisplayServer::X11 => {
                    return Err(AppError::unsupported(
                        "Wayland text insertion is not supported in an X11 session",
                    ));
                }
                DisplayServer::Unknown => {
                    return Err(AppError::unsupported(
                        "no Wayland display session is available",
                    ));
                }
                DisplayServer::Wayland => {}
            }
            Self::connect(
                PortalEndpoint::default_desktop(),
                None,
                insertion,
                wayland,
                paste_shortcut,
                token_store,
            )
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (paste_shortcut, token_store);
            Err(AppError::unsupported(
                "Wayland text insertion is only supported on Linux",
            ))
        }
    }

    /// Connects explicitly to a named D-Bus portal service and optional Wayland compositor socket
    /// path without inspecting session display environment variables, for integration tests.
    #[cfg(target_os = "linux")]
    pub fn for_endpoints(
        bus_address: Option<String>,
        portal_destination: impl Into<String>,
        wayland_socket_path: Option<PathBuf>,
        insertion: InsertionTuning,
        wayland: WaylandTuning,
        paste_shortcut: PasteShortcut,
        restore_token_path: Option<PathBuf>,
    ) -> AppResult<Self> {
        insertion.validate()?;
        wayland.validate()?;
        let destination = portal_destination.into();
        if destination.trim().is_empty() {
            return Err(AppError::validation(
                "portal D-Bus destination must not be empty",
            ));
        }
        let token_store = RestoreTokenStore::new(restore_token_path)?;
        Self::connect(
            PortalEndpoint::custom(bus_address, destination),
            wayland_socket_path,
            insertion,
            wayland,
            paste_shortcut,
            token_store,
        )
    }

    #[cfg(target_os = "linux")]
    fn connect(
        endpoint: PortalEndpoint,
        wayland_socket_path: Option<PathBuf>,
        insertion: InsertionTuning,
        wayland: WaylandTuning,
        paste_shortcut: PasteShortcut,
        token_store: RestoreTokenStore,
    ) -> AppResult<Self> {
        let connect_timeout = Duration::from_millis(wayland.portal_connect_timeout_ms);
        let portal_version = probe_remote_desktop(&endpoint, connect_timeout)?;
        let shared_tuning = Arc::new(Mutex::new(insertion.clone()));
        let foreground_is_self = Arc::new(Mutex::new(None));
        let keyboard = RemoteDesktopKeyboard::new(
            endpoint,
            portal_version,
            token_store,
            wayland,
            Arc::clone(&foreground_is_self),
        );
        let clipboard = WaylandDataControlClipboard::try_start(
            wayland_socket_path,
            Arc::clone(&shared_tuning),
            connect_timeout,
        )?;
        let inserter = match clipboard {
            Some(cb) => WaylandInserter::with_clipboard(
                cb.support(),
                cb,
                keyboard,
                insertion,
                paste_shortcut,
            ),
            None => WaylandInserter::without_clipboard(keyboard, insertion),
        };
        Ok(Self {
            inserter,
            shared_tuning,
            foreground_is_self,
        })
    }

    /// Reports which background Wayland clipboard protocol was detected at construction.
    pub fn clipboard_support(&self) -> WaylandClipboardSupport {
        #[cfg(target_os = "linux")]
        {
            self.inserter.clipboard_support()
        }
        #[cfg(not(target_os = "linux"))]
        {
            WaylandClipboardSupport::Unavailable
        }
    }

    /// Updates insertion tuning parameters for subsequent insertions after validating them.
    pub fn set_tuning(&self, tuning: InsertionTuning) -> AppResult<()> {
        tuning.validate()?;
        #[cfg(target_os = "linux")]
        {
            *self
                .shared_tuning
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = tuning.clone();
            self.inserter.set_tuning(tuning);
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = tuning;
        }
        Ok(())
    }

    /// Updates the paste shortcut sent by subsequent pastes.
    pub fn set_paste_shortcut(&self, shortcut: PasteShortcut) {
        #[cfg(target_os = "linux")]
        {
            self.inserter.set_paste_shortcut(shortcut);
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = shortcut;
        }
    }

    /// Supplies a foreground-focus check for Wayland, where compositors do not expose the active
    /// client PID to background tools. When `check` returns `true` and a background clipboard is
    /// available, insertions copy directly instead of pasting to the application itself.
    pub fn set_foreground_is_self(&self, check: impl Fn() -> bool + Send + Sync + 'static) {
        #[cfg(target_os = "linux")]
        {
            *self
                .foreground_is_self
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = Some(Arc::new(check));
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = check;
        }
    }

    /// Configures whether this application's own foreground window currently accepts pasted or
    /// typed text.
    pub fn set_self_accepts_input(&self, check: impl Fn() -> bool + Send + Sync + 'static) {
        #[cfg(target_os = "linux")]
        {
            self.inserter.set_self_accepts_input(check);
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = check;
        }
    }
}

impl TextInjector for WaylandTextInjector {
    fn insert(&self, text: &str, method: InsertMethod) -> AppResult<InsertOutcome> {
        #[cfg(target_os = "linux")]
        {
            self.inserter.insert(text, method)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (text, method);
            Err(AppError::unsupported(
                "Wayland text insertion is only supported on Linux",
            ))
        }
    }

    fn replace_pending(&self, previous: &str, next: &str) -> AppResult<InsertOutcome> {
        #[cfg(target_os = "linux")]
        {
            self.inserter.replace_pending(previous, next)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (previous, next);
            Err(AppError::unsupported(
                "Wayland text insertion is only supported on Linux",
            ))
        }
    }

    fn check_injection_warning(&self) -> Option<InjectionWarning> {
        #[cfg(target_os = "linux")]
        {
            self.inserter.check_injection_warning()
        }
        #[cfg(not(target_os = "linux"))]
        {
            None
        }
    }
}
