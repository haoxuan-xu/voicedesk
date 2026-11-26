//! Per-keycode directional suppression window preventing synthetic XTest keystrokes emitted by
//! [`crate::X11TextInjector`] from triggering or interrupting [`crate::X11HotkeySource`].
//!
//! Unlike platforms that tag synthetic input events with a custom marker, X11's XTest extension
//! delivers synthetic `XI_RawKey*` and grabbed core key events on a separate watcher connection.
//! Each `(keycode, direction)` pair stays suppressed only for the synthesized direction from
//! before its synthetic event is sent until a short trailing window after the X server syncs,
//! so re-pressing a modifier never swallows a physical key release.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use crate::clock::now_ms;
use crate::x11::keys::X11Keycode;

/// Direction of a synthesized X11 key event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum KeyDirection {
    Down,
    Up,
}

#[derive(Debug, Clone, Copy, Default)]
struct Slot {
    active: usize,
    ended_ms: Option<u64>,
}

/// Shared registry of X11 `(keycode, direction)` pairs currently being synthesized or within
/// their post-send suppression window.
#[derive(Debug, Default)]
pub struct SyntheticKeySuppression {
    slots: Mutex<BTreeMap<(X11Keycode, KeyDirection), Slot>>,
}

impl SyntheticKeySuppression {
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the process-wide suppression registry for `display` (or the current `DISPLAY`
    /// environment variable when `None`), so an [`crate::X11HotkeySource`] and
    /// [`crate::X11TextInjector`] connected to the same X server share one registry while tests
    /// running on separate displays stay isolated.
    pub fn shared_for_display(display: Option<&str>) -> Arc<Self> {
        static REGISTRY: OnceLock<Mutex<BTreeMap<String, Arc<SyntheticKeySuppression>>>> =
            OnceLock::new();
        let key = normalize_display_key(display);
        let registry = REGISTRY.get_or_init(|| Mutex::new(BTreeMap::new()));
        let mut map = registry.lock().unwrap_or_else(PoisonError::into_inner);
        Arc::clone(map.entry(key).or_insert_with(|| Arc::new(Self::new())))
    }

    /// Marks `(keycode, direction)` as actively being synthesized until a matching [`Self::end`]
    /// or [`Self::cancel`] call.
    pub fn begin(&self, keycode: X11Keycode, direction: KeyDirection) {
        let mut slots = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
        let slot = slots.entry((keycode, direction)).or_default();
        slot.active = slot.active.saturating_add(1);
        slot.ended_ms = None;
    }

    /// Ends one active synthesis scope for `(keycode, direction)`, starting the trailing
    /// suppression window at `ended_ms` once the last active scope finishes.
    pub fn end(&self, keycode: X11Keycode, direction: KeyDirection, ended_ms: u64) {
        let mut slots = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(slot) = slots.get_mut(&(keycode, direction)) else {
            return;
        };
        slot.active = slot.active.saturating_sub(1);
        if slot.active == 0 {
            slot.ended_ms = Some(ended_ms);
        }
    }

    /// Ends one active synthesis scope without starting a trailing window.
    pub fn cancel(&self, keycode: X11Keycode, direction: KeyDirection) {
        let mut slots = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(slot) = slots.get_mut(&(keycode, direction)) else {
            return;
        };
        slot.active = slot.active.saturating_sub(1);
        if slot.active == 0 && slot.ended_ms.is_none() {
            slots.remove(&(keycode, direction));
        }
    }

    /// Begins suppressing both press and release events for every keycode in `keycodes` and
    /// returns a guard that ends their active scopes on drop using the monotonic package clock.
    pub fn guard(&self, keycodes: impl IntoIterator<Item = X11Keycode>) -> SyntheticKeyGuard<'_> {
        let mut tracked = Vec::new();
        for keycode in keycodes {
            for direction in [KeyDirection::Down, KeyDirection::Up] {
                self.begin(keycode, direction);
                tracked.push((keycode, direction));
            }
        }
        SyntheticKeyGuard {
            suppression: self,
            tracked,
            finished: false,
        }
    }

    /// Begins suppressing only `direction` events for every keycode in `keycodes`.
    pub fn guard_direction(
        &self,
        keycodes: impl IntoIterator<Item = X11Keycode>,
        direction: KeyDirection,
    ) -> SyntheticKeyGuard<'_> {
        let mut tracked = Vec::new();
        for keycode in keycodes {
            self.begin(keycode, direction);
            tracked.push((keycode, direction));
        }
        SyntheticKeyGuard {
            suppression: self,
            tracked,
            finished: false,
        }
    }

    /// Whether an X11 event for `(keycode, direction)` observed at `event_ms` falls within an
    /// active synthesis scope or within `window_ms` after the last scope ended.
    pub fn is_suppressed(
        &self,
        keycode: X11Keycode,
        direction: KeyDirection,
        event_ms: u64,
        window_ms: u64,
    ) -> bool {
        let mut slots = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
        let key = (keycode, direction);
        let Some(slot) = slots.get(&key).copied() else {
            return false;
        };
        if slot.active > 0 {
            return true;
        }
        if let Some(ended_ms) = slot.ended_ms {
            if event_ms <= ended_ms.saturating_add(window_ms) {
                return true;
            }
            slots.remove(&key);
        }
        false
    }
}

/// RAII scope that keeps a batch of X11 `(keycode, direction)` entries suppressed until dropped,
/// finished, or cancelled.
pub struct SyntheticKeyGuard<'a> {
    suppression: &'a SyntheticKeySuppression,
    tracked: Vec<(X11Keycode, KeyDirection)>,
    finished: bool,
}

impl SyntheticKeyGuard<'_> {
    /// Ends the guard at an explicit monotonic timestamp, for deterministic tests.
    pub fn finish_at(mut self, ended_ms: u64) {
        self.finish(ended_ms);
    }

    /// Ends the guard without starting a trailing suppression window.
    pub fn cancel(mut self) {
        if self.finished {
            return;
        }
        self.finished = true;
        for &(keycode, direction) in &self.tracked {
            self.suppression.cancel(keycode, direction);
        }
    }

    fn finish(&mut self, ended_ms: u64) {
        if self.finished {
            return;
        }
        self.finished = true;
        for &(keycode, direction) in &self.tracked {
            self.suppression.end(keycode, direction, ended_ms);
        }
    }
}

impl Drop for SyntheticKeyGuard<'_> {
    fn drop(&mut self) {
        self.finish(now_ms());
    }
}

fn normalize_display_key(display: Option<&str>) -> String {
    display
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            std::env::var("DISPLAY")
                .ok()
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty())
        })
        .unwrap_or_default()
}
