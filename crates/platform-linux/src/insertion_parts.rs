//! Small traits abstracting the X11 clipboard, keyboard injection and grab detection so the
//! full insertion state machine can be unit-tested deterministically on any OS.

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use dictation_types::{AppResult, PasteShortcut};

use crate::clipboard_contents::{ClipboardContents, ClipboardSnapshot};

/// Paste shortcuts usable on Linux (X11 and Wayland).
pub const SUPPORTED_PASTE_SHORTCUTS: &[PasteShortcut] = &[
    PasteShortcut::Standard,
    PasteShortcut::CtrlShiftV,
    PasteShortcut::ShiftInsert,
];

/// Identifies a specific selection ownership acquisition made by our clipboard owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct OwnershipToken(pub u64);

pub trait Clipboard: Send + Sync {
    /// Captures all safe targets currently held by the `CLIPBOARD` selection owner, or reports
    /// that the selection is partially or completely unreadable.
    fn contents(&self) -> AppResult<ClipboardSnapshot>;

    /// Takes ownership of `CLIPBOARD` and serves `text`. When `transient` is true, advertises
    /// the privacy hint so history managers can skip temporary text.
    fn write_text(&self, text: &str, transient: bool) -> AppResult<OwnershipToken>;

    /// Takes ownership of `CLIPBOARD` marked transient and reports every content read or
    /// ownership loss (`SelectionClear`) through `offer`.
    fn offer_text(&self, text: &str, offer: &Arc<TextOffer>) -> AppResult<OwnershipToken>;

    /// Unconditionally puts `contents` back on `CLIPBOARD` (or releases ownership when empty).
    /// Used to undo a partially failed clipboard takeover before an ownership token exists.
    fn restore(&self, contents: &ClipboardContents) -> AppResult<()>;

    /// Atomically verifies that `token` still owns `CLIPBOARD` without intervening ownership
    /// loss, then restores `contents` (or releases ownership when empty). Returns `Ok(true)` if
    /// restored, or `Ok(false)` if another application took over `CLIPBOARD` in the meantime.
    fn restore_if_owned(
        &self,
        token: OwnershipToken,
        contents: &ClipboardContents,
    ) -> AppResult<bool>;
}

pub trait Keyboard: Send + Sync {
    /// Whether keys sent right now would go to a window belonging to this application itself.
    fn goes_to_self(&self) -> bool {
        false
    }

    /// Sends the chosen paste shortcut to the focused window.
    fn paste(&self, shortcut: PasteShortcut) -> AppResult<()>;

    /// Sends one backspace key press and release.
    fn backspace(&self) -> AppResult<()>;

    /// Types `text` via synthetic keyboard events, waiting `key_interval` between consecutive
    /// character strokes when non-zero. Newlines are sent as character keysyms rather than
    /// triggering the Return/submit key.
    fn type_text(&self, text: &str, key_interval: Duration) -> AppResult<()>;
}

/// Checks whether another X11 client currently holds an exclusive keyboard grab (`GrabKeyboard`)
/// that prevents synthetic keystrokes from reaching the focused application.
pub trait KeyboardGrabProbe: Send + Sync {
    fn is_keyboard_grabbed(&self) -> bool;
}

/// What has happened to offered clipboard text since the paste keys went out.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OfferNews {
    /// When an application last asked for the offered text content after keys started.
    pub last_read: Option<Instant>,
    /// Something else took `CLIPBOARD` ownership (`SelectionClear`).
    pub replaced: bool,
    /// Another paste request is queued behind this one.
    pub superseded: bool,
    /// Something requested the text content before the paste keys went out.
    pub taken_before_keys: bool,
    /// Monotonic counter incremented on every visible state transition.
    pub changes: u64,
}

#[derive(Debug, Default)]
struct OfferState {
    counting: bool,
    news: OfferNews,
}

/// Observes `SelectionRequest` reads and `SelectionClear` ownership loss for a single paste.
/// Reads count as paste consumption only from [`Self::start_counting`] on, so a clipboard
/// manager reading the selection before the paste keys go out does not pass for the target app.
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

    /// Blocks until either `timeout` elapses or new offer events arrive after `seen`.
    pub fn wait_for_news(&self, seen: &OfferNews, timeout: Duration) {
        let state = self.lock();
        let _ = self
            .changed
            .wait_timeout_while(state, timeout, |state| state.news.changes == seen.changes)
            .unwrap_or_else(PoisonError::into_inner);
    }
}
