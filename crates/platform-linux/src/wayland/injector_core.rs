//! Platform-independent Wayland text insertion coordinator.
//!
//! When a background data-control clipboard protocol (`ext-data-control-v1` or
//! `zwlr-data-control-manager-v1`) is available, delegates to [`Inserter`] for full clipboard
//! snapshotting, real read detection, and restoration. When no background clipboard protocol is
//! exposed by the compositor, paste methods fall back honestly to simulated typing without
//! fabricating `PasteRead::Read`, and `CopyOnly` returns `ErrorKind::Unsupported`.

use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use dictation_api::TextInjector;
use dictation_types::{
    AppError, AppResult, InjectionWarning, InsertMethod, InsertOutcome, PasteShortcut,
};

use crate::config::InsertionTuning;
use crate::insertion::Inserter;
use crate::insertion_parts::{Clipboard, Keyboard, KeyboardGrabProbe};
use crate::typing_edit::typing_edit;
use crate::wayland::data_control_state::WaylandClipboardSupport;

const NO_DATA_CONTROL_PASTE_FALLBACK: &str = "Wayland compositor does not expose a data-control clipboard protocol; fell back to simulated typing";
const NO_DATA_CONTROL_COPY_UNSUPPORTED: &str = "Wayland compositor does not expose a data-control clipboard protocol for background clipboard access";

/// Wayland compositors do not expose another client's password-field or exclusive-keyboard state
/// to background clients, so grab warnings are never fabricated.
struct NoGrabProbe;

impl KeyboardGrabProbe for NoGrabProbe {
    fn is_keyboard_grabbed(&self) -> bool {
        false
    }
}

enum Backend<C, K> {
    WithClipboard(Inserter<C, K, NoGrabProbe>),
    TypingOnly {
        keyboard: K,
        tuning: Mutex<InsertionTuning>,
        typing: Mutex<()>,
    },
}

/// Platform-independent Wayland insertion state machine built over an optional background
/// [`Clipboard`] and a [`Keyboard`] (backed by `org.freedesktop.portal.RemoteDesktop` on Linux).
pub struct WaylandInserter<C, K> {
    support: WaylandClipboardSupport,
    backend: Backend<C, K>,
}

impl<C: Clipboard, K: Keyboard> WaylandInserter<C, K> {
    pub fn with_clipboard(
        support: WaylandClipboardSupport,
        clipboard: C,
        keyboard: K,
        tuning: InsertionTuning,
        paste_shortcut: PasteShortcut,
    ) -> Self {
        Self {
            support,
            backend: Backend::WithClipboard(Inserter::with_parts(
                clipboard,
                keyboard,
                NoGrabProbe,
                tuning,
                paste_shortcut,
            )),
        }
    }

    pub fn without_clipboard(keyboard: K, tuning: InsertionTuning) -> Self {
        Self {
            support: WaylandClipboardSupport::Unavailable,
            backend: Backend::TypingOnly {
                keyboard,
                tuning: Mutex::new(tuning),
                typing: Mutex::new(()),
            },
        }
    }

    pub fn clipboard_support(&self) -> WaylandClipboardSupport {
        self.support
    }

    pub fn set_tuning(&self, tuning: InsertionTuning) {
        match &self.backend {
            Backend::WithClipboard(inserter) => inserter.set_tuning(tuning),
            Backend::TypingOnly {
                tuning: current, ..
            } => {
                *current.lock().unwrap_or_else(PoisonError::into_inner) = tuning;
            }
        }
    }

    pub fn set_paste_shortcut(&self, shortcut: PasteShortcut) {
        if let Backend::WithClipboard(inserter) = &self.backend {
            inserter.set_paste_shortcut(shortcut);
        }
    }

    pub fn set_self_accepts_input(&self, check: impl Fn() -> bool + Send + Sync + 'static) {
        if let Backend::WithClipboard(inserter) = &self.backend {
            inserter.set_self_accepts_input(check);
        }
    }

    fn type_without_clipboard(
        keyboard: &K,
        tuning: &Mutex<InsertionTuning>,
        typing: &Mutex<()>,
        text: &str,
        diagnostic: Option<&str>,
    ) -> AppResult<InsertOutcome> {
        if !text.is_empty() {
            let _lock = typing.lock().unwrap_or_else(PoisonError::into_inner);
            let interval = Duration::from_millis(
                tuning
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .typing_key_interval_ms,
            );
            keyboard.type_text(text, interval)?;
        }
        let mut outcome = InsertOutcome::success(InsertMethod::SimulatedTyping);
        outcome.diagnostic = diagnostic.map(ToOwned::to_owned);
        Ok(outcome)
    }
}

impl<C: Clipboard, K: Keyboard> TextInjector for WaylandInserter<C, K> {
    fn insert(&self, text: &str, method: InsertMethod) -> AppResult<InsertOutcome> {
        match &self.backend {
            Backend::WithClipboard(inserter) => inserter.insert(text, method),
            Backend::TypingOnly {
                keyboard,
                tuning,
                typing,
            } => match method {
                InsertMethod::PasteWithClipboardRestore | InsertMethod::PasteKeepingText => {
                    Self::type_without_clipboard(
                        keyboard,
                        tuning,
                        typing,
                        text,
                        Some(NO_DATA_CONTROL_PASTE_FALLBACK),
                    )
                }
                InsertMethod::SimulatedTyping => {
                    Self::type_without_clipboard(keyboard, tuning, typing, text, None)
                }
                InsertMethod::CopyOnly => {
                    Err(AppError::unsupported(NO_DATA_CONTROL_COPY_UNSUPPORTED))
                }
            },
        }
    }

    fn replace_pending(&self, previous: &str, next: &str) -> AppResult<InsertOutcome> {
        match &self.backend {
            Backend::WithClipboard(inserter) => inserter.replace_pending(previous, next),
            Backend::TypingOnly {
                keyboard,
                tuning,
                typing,
            } => {
                let edit = typing_edit(previous, next);
                if edit.is_empty() {
                    return Ok(InsertOutcome::success(InsertMethod::SimulatedTyping));
                }
                let _lock = typing.lock().unwrap_or_else(PoisonError::into_inner);
                let interval = Duration::from_millis(
                    tuning
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .replace_key_interval_ms,
                );
                let mut sent_any = false;
                let pause = |sent_any: &mut bool| {
                    if *sent_any && !interval.is_zero() {
                        std::thread::sleep(interval);
                    }
                    *sent_any = true;
                };
                for _ in 0..edit.backspaces {
                    pause(&mut sent_any);
                    keyboard.backspace()?;
                }
                if !edit.insert.is_empty() {
                    pause(&mut sent_any);
                    keyboard.type_text(edit.insert, interval)?;
                }
                Ok(InsertOutcome::success(InsertMethod::SimulatedTyping))
            }
        }
    }

    fn check_injection_warning(&self) -> Option<InjectionWarning> {
        None
    }
}
