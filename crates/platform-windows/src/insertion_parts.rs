//! Small traits and state types for text insertion so ordering, restoration, delayed-rendering
//! detection, and elevation warnings are testable on every operating system.

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use dictation_types::{AppResult, PasteShortcut};

use crate::clipboard_contents::{ClipboardContents, ClipboardSnapshot};

/// Paste shortcuts usable on Windows.
pub const SUPPORTED_PASTE_SHORTCUTS: &[PasteShortcut] = &[
    PasteShortcut::Standard,
    PasteShortcut::CtrlShiftV,
    PasteShortcut::ShiftInsert,
];

/// Identifies a single clipboard ownership claim created by [`Clipboard::offer_text`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct OwnershipToken(pub u64);

pub trait Clipboard: Send + Sync {
    /// Captures all restorable formats currently on the clipboard, or reports that the clipboard
    /// holds non-empty unreadable/unsupported data.
    fn snapshot(&self) -> AppResult<ClipboardSnapshot>;

    /// Claims clipboard ownership with delayed rendering (`SetClipboardData` with a null handle)
    /// for `CF_UNICODETEXT` and transient history-exclusion markers. When another application
    /// triggers `WM_RENDERFORMAT`, the text is materialized and `offer` is notified of the read;
    /// when another application empties the clipboard (`WM_DESTROYCLIPBOARD`), `offer` is notified
    /// of replacement.
    fn offer_text(&self, text: &str, offer: &Arc<TextOffer>) -> AppResult<OwnershipToken>;

    /// Writes `text` directly as `CF_UNICODETEXT`. When `transient` is true, also writes
    /// Windows clipboard-history exclusion markers.
    fn write_text(&self, text: &str, transient: bool) -> AppResult<()>;

    /// Restores `contents` to the clipboard (empty contents empty it). When `expected` is `Some`,
    /// restoration proceeds only if the clipboard is still owned under that token (checked while
    /// holding the clipboard open) and returns `Ok(false)` if another application took over.
    fn restore(
        &self,
        contents: &ClipboardContents,
        expected: Option<OwnershipToken>,
    ) -> AppResult<bool>;

    /// Updates retry parameters for `OpenClipboard` contention.
    fn set_open_retry(&self, _attempts: u32, _interval_ms: u64) {}

    /// Updates the maximum time to wait when reading a clipboard snapshot, in milliseconds.
    fn set_read_timeout(&self, _timeout_ms: u64) {}
}

pub trait Keyboard: Send + Sync {
    /// Whether keys sent right now would go to a window belonging to this application itself.
    fn goes_to_self(&self) -> bool {
        false
    }

    /// Sends the chosen paste shortcut to the foreground window.
    fn paste(&self, shortcut: PasteShortcut) -> AppResult<()>;

    /// Presses and releases Backspace once to delete one user-perceived character before the
    /// cursor.
    fn backspace(&self) -> AppResult<()>;

    /// Sends UTF-16 code units via `KEYEVENTF_UNICODE` without altering clipboard contents.
    fn type_units(&self, units: &[u16]) -> AppResult<()>;
}

/// Elevation status observed when inspecting a foreground process token.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessElevation {
    NotElevated,
    Elevated,
    /// Opening the foreground process or querying its token returned `ERROR_ACCESS_DENIED`,
    /// which happens for elevated or protected higher-privilege processes.
    AccessDenied,
    /// No foreground window or the process exited before its token could be queried.
    Unavailable,
}

/// Whether UIPI blocks `SendInput` from our process to the foreground window.
pub fn is_blocked_by_elevation(current_elevated: bool, foreground: ProcessElevation) -> bool {
    if current_elevated {
        return false;
    }
    matches!(
        foreground,
        ProcessElevation::Elevated | ProcessElevation::AccessDenied
    )
}

/// Queries whether the current foreground window belongs to an elevated process that blocks
/// synthetic input from a non-elevated injector.
pub trait ElevationCheck: Send + Sync {
    fn is_foreground_elevated_blocked(&self) -> bool;
}

/// Observed lifecycle events for text offered via delayed rendering.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OfferNews {
    /// When an application last requested the delayed-rendered text after paste keys went out.
    pub last_read: Option<Instant>,
    /// Another application took ownership of the clipboard (`WM_DESTROYCLIPBOARD`).
    pub replaced: bool,
    /// Another paste request arrived while this one is waiting.
    pub superseded: bool,
    /// Something requested the delayed-rendered format before paste keys went out, so Windows
    /// materialized the buffer and answers later readers itself without another `WM_RENDERFORMAT`.
    pub taken_before_keys: bool,
    /// Monotonic counter incremented on every state change to avoid missed wakeups.
    pub changes: u64,
}

#[derive(Debug, Default)]
struct OfferState {
    counting: bool,
    news: OfferNews,
}

/// Tracks delayed-rendering callbacks (`WM_RENDERFORMAT`, `WM_DESTROYCLIPBOARD`) for one paste.
/// Reads before [`Self::start_counting`] record `taken_before_keys` instead of counting as the
/// target application's paste.
#[derive(Debug, Default)]
pub struct TextOffer {
    state: Mutex<OfferState>,
    changed: Condvar,
}

impl TextOffer {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, OfferState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn start_counting(&self) {
        self.lock().counting = true;
    }

    pub fn note_read(&self) {
        let mut state = self.lock();
        if state.counting {
            state.news.last_read = Some(Instant::now());
            state.news.changes += 1;
            self.changed.notify_all();
        } else {
            state.news.taken_before_keys = true;
        }
    }

    pub fn note_replaced(&self) {
        let mut state = self.lock();
        state.news.replaced = true;
        state.news.changes += 1;
        self.changed.notify_all();
    }

    pub fn note_superseded(&self) {
        let mut state = self.lock();
        state.news.superseded = true;
        state.news.changes += 1;
        self.changed.notify_all();
    }

    pub fn news(&self) -> OfferNews {
        self.lock().news
    }

    /// Blocks up to `timeout` until news changes from `seen`.
    pub fn wait_for_news(&self, seen: &OfferNews, timeout: Duration) {
        let state = self.lock();
        let _ = self
            .changed
            .wait_timeout_while(state, timeout, |state| state.news.changes == seen.changes)
            .unwrap_or_else(PoisonError::into_inner);
    }
}
