use std::collections::BTreeSet;

use dictation_types::ModifierKey;

use crate::x11::keys::{MAIN_BUTTONS, X11Button, X11Keycode, keycode_of_modifier};

/// Queries the live X11 server for whether a key or pointer button is physically down right now,
/// allowing the matcher to recover if a release event was lost.
pub trait KeyState: Send {
    fn key_down(&self, keycode: X11Keycode) -> bool;
    fn button_down(&self, button: X11Button) -> bool;
}

/// Physically pressed keys and buttons as observed through raw input events.
///
/// Lock states (Caps Lock, Num Lock, Scroll Lock) are intentionally excluded from `held`: once a
/// lock key is released, its lock indicator stays active in X11 without affecting shortcut
/// matching.
#[derive(Default)]
pub(crate) struct KeysDown {
    /// Physically held left/right modifiers.
    pub(crate) held: BTreeSet<ModifierKey>,
    /// Physically held non-modifier keys (including Caps Lock / Num Lock / Scroll Lock while the
    /// key itself is still physically depressed) whose press was passed through.
    pub(crate) others: BTreeSet<X11Keycode>,
    /// Physically held pointer buttons whose press was passed through.
    pub(crate) buttons: BTreeSet<X11Button>,
    /// Non-modifier keys whose press matched a combination shortcut and is kept from the active
    /// application until released.
    pub(crate) swallowed_keys: BTreeSet<X11Keycode>,
    /// Side buttons whose press matched a shortcut and is kept from the active application until
    /// released.
    pub(crate) swallowed_buttons: BTreeSet<X11Button>,
    key_state: Option<Box<dyn KeyState>>,
}

impl KeysDown {
    pub(crate) fn with_key_state(key_state: Box<dyn KeyState>) -> Self {
        Self {
            key_state: Some(key_state),
            ..Self::default()
        }
    }

    pub(crate) fn set_key_state(&mut self, key_state: Option<Box<dyn KeyState>>) {
        self.key_state = key_state;
    }

    /// Clears tracked pressed state after missed events. Swallowed keys and buttons stay recorded
    /// so their eventual release is still matched and suppressed.
    pub(crate) fn forget(&mut self) {
        self.held.clear();
        self.others.clear();
        self.buttons.clear();
    }

    /// Drops modifiers from `held` that the X server reports are no longer physically down.
    pub(crate) fn prune_held(&mut self, except: Option<ModifierKey>) {
        let Some(state) = &self.key_state else {
            return;
        };
        if self.held.is_empty() {
            return;
        }
        self.held.retain(|modifier| {
            if Some(*modifier) == except {
                return true;
            }
            keycode_of_modifier(*modifier).is_some_and(|kc| state.key_down(kc))
        });
    }

    /// Whether no other key or pointer button is physically down (including main pointer buttons
    /// held from before watching started), after dropping any stale entries whose release was lost.
    pub(crate) fn nothing_else_down(&mut self) -> bool {
        let mut main_button_down = false;
        if let Some(state) = &self.key_state {
            self.others.retain(|kc| state.key_down(*kc));
            self.buttons.retain(|btn| state.button_down(*btn));
            self.swallowed_keys.retain(|kc| state.key_down(*kc));
            self.swallowed_buttons.retain(|btn| state.button_down(*btn));
            main_button_down = MAIN_BUTTONS.iter().any(|btn| state.button_down(*btn));
        }
        !main_button_down
            && self.others.is_empty()
            && self.buttons.is_empty()
            && self.swallowed_keys.is_empty()
            && self.swallowed_buttons.is_empty()
    }
}
