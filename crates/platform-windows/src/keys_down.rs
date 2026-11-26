use std::collections::BTreeSet;

use dictation_types::ModifierKey;

use crate::input::MouseButton;
use crate::keys::{SIDED_MODIFIERS, VirtualKey, vk};

/// Non-shortcut mouse buttons whose held state blocks lone modifiers and Caps Lock.
const MAIN_BUTTONS: &[MouseButton] = &[MouseButton::Left, MouseButton::Right, MouseButton::Middle];

/// Queries the system for whether a key or mouse button is physically down right now, so a missed
/// release (for instance while an elevated window had focus) does not leave stale state behind.
pub trait KeyState: Send {
    fn key_down(&self, key: VirtualKey) -> bool;
    fn button_down(&self, button: MouseButton) -> bool;
}

/// Keys and mouse buttons currently believed to be held down.
#[derive(Default)]
pub(crate) struct KeysDown {
    /// Sided modifiers currently held down; Caps Lock is tracked separately.
    pub(crate) held: BTreeSet<ModifierKey>,
    /// Whether the physical Caps Lock key is held down, used to ignore Windows auto-repeats.
    pub(crate) caps_lock_down: bool,
    /// Non-modifier keys held down whose press passed through to the system.
    pub(crate) others: BTreeSet<VirtualKey>,
    /// Mouse buttons held down whose press passed through to the system.
    pub(crate) buttons: BTreeSet<MouseButton>,
    /// Keys whose press was swallowed; their repeats and release stay swallowed too.
    pub(crate) swallowed_keys: BTreeSet<VirtualKey>,
    /// Mouse buttons whose press was swallowed; their release stays swallowed too.
    pub(crate) swallowed_buttons: BTreeSet<MouseButton>,
    /// Most recent physical key down seen; Windows auto-repeats only the last pressed key, so a
    /// different key arriving in between proves a subsequent down of a swallowed key is fresh.
    pub(crate) last_key_down: Option<VirtualKey>,
    key_state: Option<Box<dyn KeyState>>,
}

impl KeysDown {
    pub(crate) fn with_key_state(key_state: Box<dyn KeyState>) -> Self {
        Self {
            key_state: Some(key_state),
            ..Self::default()
        }
    }

    /// Forgets passed-through state after missed events. Swallowed keys and buttons stay tracked
    /// so their eventual releases remain kept from applications.
    pub(crate) fn forget(&mut self) {
        self.held.clear();
        self.caps_lock_down = false;
        self.others.clear();
        self.buttons.clear();
        if !self
            .last_key_down
            .is_some_and(|key| self.swallowed_keys.contains(&key))
        {
            self.last_key_down = None;
        }
    }

    pub(crate) fn clear_last_if(&mut self, key: VirtualKey) {
        if self.last_key_down == Some(key) {
            self.last_key_down = None;
        }
    }

    /// Drops modifiers from `held` that `KeyState` reports are no longer down, excluding
    /// `exclude` because Windows updates its async key-state table only after the low-level hook
    /// passes the event on.
    ///
    /// Never inserts modifiers from `KeyState`: on AltGr layouts Windows emits a synthetic
    /// `VK_LCONTROL` (filtered by `normalize_virtual_key`) that still sets `GetAsyncKeyState`,
    /// which would otherwise corrupt Right Alt shortcuts into `LeftControl + RightAlt`.
    pub(crate) fn sync_modifiers(&mut self, exclude: Option<VirtualKey>) {
        let Some(state) = &self.key_state else {
            return;
        };
        for &(modifier, code) in SIDED_MODIFIERS {
            if exclude == Some(code) {
                continue;
            }
            if !state.key_down(code) {
                self.held.remove(&modifier);
            }
        }
        if exclude != Some(vk::CAPS_LOCK) && self.caps_lock_down && !state.key_down(vk::CAPS_LOCK) {
            self.caps_lock_down = false;
        }
    }

    /// Returns whether `key` (which was passed through when first pressed) is still physically
    /// down according to `KeyState`. `None` when no hardware state source is configured.
    pub(crate) fn passed_key_still_down(&self, key: VirtualKey) -> Option<bool> {
        self.key_state.as_ref().map(|state| state.key_down(key))
    }

    /// Whether no other key or mouse button is down, after dropping passed-through entries that
    /// the system reports as already released. Swallowed entries are never dropped via `KeyState`
    /// because Windows does not update async key state for swallowed events.
    pub(crate) fn nothing_else_down(&mut self, ignore_caps_lock: bool) -> bool {
        let mut main_button_down = false;
        if let Some(state) = &self.key_state {
            self.others.retain(|key| state.key_down(*key));
            self.buttons.retain(|button| state.button_down(*button));
            if !ignore_caps_lock && self.caps_lock_down && !state.key_down(vk::CAPS_LOCK) {
                self.caps_lock_down = false;
            }
            main_button_down = MAIN_BUTTONS.iter().any(|button| state.button_down(*button));
        }
        !main_button_down
            && (ignore_caps_lock || !self.caps_lock_down)
            && self.others.is_empty()
            && self.buttons.is_empty()
            && self.swallowed_keys.is_empty()
            && self.swallowed_buttons.is_empty()
    }
}
