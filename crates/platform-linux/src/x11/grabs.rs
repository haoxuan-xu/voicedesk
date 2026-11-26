//! Computes X11 passive key and button grabs (`XGrabKey` / `XGrabButton`) from registered
//! triggers and the X server's modifier mapping, expanding lock modifier bits (Caps Lock, Num
//! Lock, Scroll Lock) so active locks never bypass grabs.

use std::collections::{BTreeMap, BTreeSet};

use crate::x11::keys::{ModBits, X11Button, X11Keycode, kc, keycode_of_modifier, keysym, mod_bits};
use crate::x11::trigger::Trigger;

/// A single passive `XGrabKey` target on the root window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct KeyGrab {
    pub keycode: X11Keycode,
    pub modifiers: ModBits,
}

/// A single passive `XGrabButton` target on the root window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ButtonGrab {
    pub button: X11Button,
    pub modifiers: ModBits,
}

/// The complete set of passive X11 grabs required for the currently registered bindings.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GrabPlan {
    pub keys: BTreeSet<KeyGrab>,
    pub buttons: BTreeSet<ButtonGrab>,
}

/// Incremental changes needed to move from one [`GrabPlan`] to another without disturbing
/// unchanged grabs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GrabDiff {
    pub ungrab_keys: Vec<KeyGrab>,
    pub grab_keys: Vec<KeyGrab>,
    pub ungrab_buttons: Vec<ButtonGrab>,
    pub grab_buttons: Vec<ButtonGrab>,
}

impl GrabPlan {
    pub fn diff(&self, next: &Self) -> GrabDiff {
        GrabDiff {
            ungrab_keys: self.keys.difference(&next.keys).copied().collect(),
            grab_keys: next.keys.difference(&self.keys).copied().collect(),
            ungrab_buttons: self.buttons.difference(&next.buttons).copied().collect(),
            grab_buttons: next.buttons.difference(&self.buttons).copied().collect(),
        }
    }
}

/// Maps physical X11 modifier keycodes to their core `ModMask` bits and tracks which `ModMask`
/// bits represent lock modifiers (`Lock`, `NumLock`, `ScrollLock`) to ignore during passive grabs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModifierMap {
    keycode_to_mask: BTreeMap<X11Keycode, ModBits>,
    ignored_lock_masks: Vec<ModBits>,
}

impl ModifierMap {
    /// Standard Linux evdev mapping (Shift, Lock, Control, Mod1=Alt, Mod2=NumLock, Mod4=Super).
    /// Used in tests and as a baseline when no X server is attached.
    pub fn standard_evdev() -> Self {
        let mut keycode_to_mask = BTreeMap::new();
        keycode_to_mask.insert(kc::LEFT_SHIFT, mod_bits::SHIFT);
        keycode_to_mask.insert(kc::RIGHT_SHIFT, mod_bits::SHIFT);
        keycode_to_mask.insert(kc::LEFT_CONTROL, mod_bits::CONTROL);
        keycode_to_mask.insert(kc::RIGHT_CONTROL, mod_bits::CONTROL);
        keycode_to_mask.insert(kc::LEFT_ALT, mod_bits::MOD1);
        keycode_to_mask.insert(kc::RIGHT_ALT, mod_bits::MOD1);
        keycode_to_mask.insert(kc::LEFT_META, mod_bits::MOD4);
        keycode_to_mask.insert(kc::RIGHT_META, mod_bits::MOD4);
        Self {
            keycode_to_mask,
            ignored_lock_masks: vec![mod_bits::LOCK, mod_bits::MOD2],
        }
    }

    /// Builds a modifier map from the raw tables returned by X11 `GetModifierMapping` and
    /// `GetKeyboardMapping`.
    ///
    /// `modifier_keycodes` contains 8 rows of `keycodes_per_modifier` entries (Shift, Lock,
    /// Control, Mod1..Mod5 in order). `keysyms` contains `keysyms_per_keycode` entries per
    /// keycode starting at `min_keycode`.
    pub fn from_x11_tables(
        keycodes_per_modifier: usize,
        modifier_keycodes: &[X11Keycode],
        min_keycode: X11Keycode,
        keysyms_per_keycode: usize,
        keysyms: &[u32],
    ) -> Self {
        let mut keycode_to_mask: BTreeMap<X11Keycode, ModBits> = BTreeMap::new();
        let mut ignored_locks = BTreeSet::new();
        ignored_locks.insert(mod_bits::LOCK);

        let keycode_has_keysym = |keycode: X11Keycode, target: u32| -> bool {
            if keysyms_per_keycode == 0 || keycode < min_keycode {
                return false;
            }
            let offset = usize::from(keycode - min_keycode).saturating_mul(keysyms_per_keycode);
            keysyms
                .get(offset..offset.saturating_add(keysyms_per_keycode))
                .is_some_and(|row| row.contains(&target))
        };

        for row in 0..8usize {
            let bit: ModBits = 1u16 << row;
            let start = row.saturating_mul(keycodes_per_modifier);
            let Some(entries) =
                modifier_keycodes.get(start..start.saturating_add(keycodes_per_modifier))
            else {
                break;
            };
            for &keycode in entries {
                if keycode == 0 {
                    continue;
                }
                if bit != mod_bits::LOCK {
                    *keycode_to_mask.entry(keycode).or_insert(mod_bits::NONE) |= bit;
                }
                if keycode_has_keysym(keycode, keysym::NUM_LOCK)
                    || keycode_has_keysym(keycode, keysym::SCROLL_LOCK)
                {
                    ignored_locks.insert(bit);
                }
            }
        }

        Self {
            keycode_to_mask,
            ignored_lock_masks: ignored_locks.into_iter().collect(),
        }
    }

    pub fn mask_for_keycode(&self, keycode: X11Keycode) -> ModBits {
        self.keycode_to_mask
            .get(&keycode)
            .copied()
            .unwrap_or(mod_bits::NONE)
    }

    pub fn ignored_lock_masks(&self) -> &[ModBits] {
        &self.ignored_lock_masks
    }

    /// Expands `base` with every subset of lock modifier bits that are not already part of `base`.
    pub fn expand_lock_masks(&self, base: ModBits) -> Vec<ModBits> {
        let mut expanded = vec![base];
        for &lock_bit in &self.ignored_lock_masks {
            if base & lock_bit != 0 {
                continue;
            }
            let current_len = expanded.len();
            for i in 0..current_len {
                expanded.push(expanded[i] | lock_bit);
            }
        }
        expanded
    }

    pub(crate) fn plan_triggers<'a>(
        &self,
        triggers: impl IntoIterator<Item = &'a Trigger>,
    ) -> GrabPlan {
        let mut plan = GrabPlan::default();
        for trigger in triggers {
            match trigger {
                Trigger::Combination { keycode, modifiers } => {
                    let mut base = mod_bits::NONE;
                    let mut all_mapped = true;
                    for &modifier in modifiers {
                        let mask = keycode_of_modifier(modifier)
                            .map(|kc| self.mask_for_keycode(kc))
                            .unwrap_or(mod_bits::NONE);
                        if mask == mod_bits::NONE {
                            all_mapped = false;
                            break;
                        }
                        base |= mask;
                    }
                    if all_mapped {
                        for mods in self.expand_lock_masks(base) {
                            plan.keys.insert(KeyGrab {
                                keycode: *keycode,
                                modifiers: mods,
                            });
                        }
                    }
                }
                Trigger::Modifiers(_) | Trigger::CapsLock => {}
                Trigger::MouseButton(button) => {
                    for mods in self.expand_lock_masks(mod_bits::NONE) {
                        plan.buttons.insert(ButtonGrab {
                            button: *button,
                            modifiers: mods,
                        });
                    }
                }
            }
        }
        plan
    }
}
