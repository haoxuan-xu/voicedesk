//! Pure X11 paste-chord planning over [`KeymapTable`] so modifier release, chord modifiers,
//! main key lookup, and synthetic-key suppression sets are testable on every OS.

use dictation_types::PasteShortcut;

use crate::x11::keymap::KeymapTable;
use crate::x11::keys::{X11Keycode, mod_bits};

/// X11 keycodes to temporarily release, press as chord modifiers, and tap for a paste shortcut.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PastePlan {
    pub release_modifiers: Vec<X11Keycode>,
    pub press_modifiers: Vec<X11Keycode>,
    pub key: X11Keycode,
}

impl PastePlan {
    /// Every keycode synthesized by the paste chord itself (for X11 synthetic-key suppression).
    pub fn synthesized_keycodes(&self) -> Vec<X11Keycode> {
        let mut keys = Vec::with_capacity(self.press_modifiers.len() + 1);
        keys.extend_from_slice(&self.press_modifiers);
        keys.push(self.key);
        keys
    }
}

/// Plans interfering modifier release, chord modifiers to press, and main keycode to tap for
/// `shortcut` given the active `table` and `QueryKeymap` bitmask.
pub fn plan_paste(table: &KeymapTable, shortcut: PasteShortcut, keymap_bits: &[u8]) -> PastePlan {
    let (keep_mask, need_ctrl, need_shift, key) = match shortcut {
        PasteShortcut::Standard => (mod_bits::CONTROL, true, false, table.paste_v_keycode()),
        PasteShortcut::CtrlShiftV => (
            mod_bits::CONTROL | mod_bits::SHIFT,
            true,
            true,
            table.paste_v_keycode(),
        ),
        PasteShortcut::ShiftInsert => (mod_bits::SHIFT, false, true, table.paste_insert_keycode()),
    };
    let release_modifiers = table.held_interfering_modifiers(keymap_bits, keep_mask);
    let mut press_modifiers = Vec::new();
    if need_ctrl && !table.is_control_held(keymap_bits) {
        press_modifiers.push(table.control_keycode());
    }
    if need_shift && !table.is_shift_held(keymap_bits) {
        press_modifiers.push(table.shift_keycode());
    }
    PastePlan {
        release_modifiers,
        press_modifiers,
        key,
    }
}
