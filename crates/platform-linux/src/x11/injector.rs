//! X11 [`TextInjector`] entry point combining ICCCM `CLIPBOARD` ownership/restoration, XTest
//! paste and typing synthesis, temporary `ChangeKeyboardMapping` for unmapped characters, and
//! `GrabKeyboard` warning detection.

use dictation_api::TextInjector;
use dictation_types::{
    AppError, AppResult, InjectionWarning, InsertMethod, InsertOutcome, PasteShortcut,
};

use crate::config::{InsertionTuning, PlatformConfig};

#[cfg(target_os = "linux")]
use crate::insertion::Inserter;
#[cfg(target_os = "linux")]
use crate::session::{DisplayServer, current_display_server};
#[cfg(target_os = "linux")]
use crate::x11::clipboard::X11Clipboard;
#[cfg(target_os = "linux")]
use crate::x11::keyboard::X11Keyboard;
#[cfg(target_os = "linux")]
use crate::x11::suppression::SyntheticKeySuppression;
#[cfg(target_os = "linux")]
use std::sync::{Arc, Mutex, PoisonError};

/// Inserts text and edits pending live text on Linux X11 sessions.
///
/// Outside a native X11 session (for example on Wayland, Wayland with a compatibility X11
/// server, missing `DISPLAY`, missing XTEST extension, or non-Linux systems), construction
/// returns [`dictation_types::ErrorKind::Unsupported`].
pub struct X11TextInjector {
    #[cfg(target_os = "linux")]
    inserter: Inserter<X11Clipboard, X11Keyboard, X11Keyboard>,
    #[cfg(target_os = "linux")]
    shared_tuning: Arc<Mutex<InsertionTuning>>,
    #[cfg(not(target_os = "linux"))]
    _unconstructible: (),
}

impl X11TextInjector {
    /// Creates an X11 text injector using the bundled package configuration.
    pub fn new(paste_shortcut: PasteShortcut) -> AppResult<Self> {
        let config = PlatformConfig::bundled()?;
        Self::with_tuning(config.insertion, paste_shortcut)
    }

    pub fn with_tuning(tuning: InsertionTuning, paste_shortcut: PasteShortcut) -> AppResult<Self> {
        tuning.validate()?;
        #[cfg(target_os = "linux")]
        {
            match current_display_server() {
                DisplayServer::Wayland => {
                    return Err(AppError::unsupported(
                        "X11 text insertion is not supported in a Wayland session",
                    ));
                }
                DisplayServer::Unknown => {
                    return Err(AppError::unsupported("no X11 display session is available"));
                }
                DisplayServer::X11 => {}
            }
            Self::connect(None, tuning, paste_shortcut)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (tuning, paste_shortcut);
            Err(AppError::unsupported(
                "X11 text insertion is only supported on Linux",
            ))
        }
    }

    /// Connects explicitly to a named X11 display (such as `:99` under Xvfb) without inspecting
    /// session environment variables.
    #[cfg(target_os = "linux")]
    pub fn for_display(
        display: impl Into<String>,
        tuning: InsertionTuning,
        paste_shortcut: PasteShortcut,
    ) -> AppResult<Self> {
        tuning.validate()?;
        let display = display.into();
        if display.trim().is_empty() {
            return Err(AppError::unsupported("X11 display name must not be empty"));
        }
        Self::connect(Some(display), tuning, paste_shortcut)
    }

    #[cfg(target_os = "linux")]
    fn connect(
        display: Option<String>,
        tuning: InsertionTuning,
        paste_shortcut: PasteShortcut,
    ) -> AppResult<Self> {
        let shared_tuning = Arc::new(Mutex::new(tuning.clone()));
        let suppression = SyntheticKeySuppression::shared_for_display(display.as_deref());
        let keyboard =
            X11Keyboard::connect(display.as_deref(), Arc::clone(&shared_tuning), suppression)?;
        let clipboard = X11Clipboard::start(display, Arc::clone(&shared_tuning))?;
        let inserter = Inserter::with_parts(
            clipboard,
            keyboard.clone(),
            keyboard,
            tuning,
            paste_shortcut,
        );
        Ok(Self {
            inserter,
            shared_tuning,
        })
    }

    /// Updates tuning parameters for subsequent insertions after validating them.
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

impl TextInjector for X11TextInjector {
    fn insert(&self, text: &str, method: InsertMethod) -> AppResult<InsertOutcome> {
        #[cfg(target_os = "linux")]
        {
            self.inserter.insert(text, method)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = (text, method);
            Err(AppError::unsupported(
                "X11 text insertion is only supported on Linux",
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
                "X11 text insertion is only supported on Linux",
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
