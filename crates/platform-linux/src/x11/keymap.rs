//! Pure X11 keyboard-mapping lookup and temporary keycode allocation planning for simulated
//! typing, paste chords and backspace synthesis.

use std::collections::{BTreeMap, BTreeSet};

use crate::x11::keys::{ModBits, X11Keycode, kc, keysym, mod_bits};
pub use crate::x11::paste::{PastePlan, plan_paste};

/// A single keystroke to emit via XTest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyStroke {
    pub keycode: X11Keycode,
    pub shift: bool,
}

/// One temporary mapping slot assigned to a keysym missing from the active keyboard layout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TempSlot {
    pub keycode: X11Keycode,
    pub keysym: u32,
    pub original_row: Vec<u32>,
}

/// A contiguous range of keycodes to write via one `ChangeKeyboardMapping` request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeymapPatch {
    pub first_keycode: X11Keycode,
    pub keycode_count: u8,
    pub keysyms_per_keycode: u8,
    pub keysyms: Vec<u32>,
}

/// One batch of keystrokes sharing a single set of temporary keycode mappings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TypingBatch {
    pub temp_slots: Vec<TempSlot>,
    pub strokes: Vec<KeyStroke>,
}

/// Parsed snapshot of the X server's core keyboard and modifier maps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeymapTable {
    min_keycode: X11Keycode,
    max_keycode: X11Keycode,
    keysyms_per_keycode: u8,
    keysyms: Vec<u32>,
    modifier_rows: [Vec<X11Keycode>; 8],
    modifier_keycodes: BTreeSet<X11Keycode>,
    lock_modifier_keycodes: BTreeSet<X11Keycode>,
}

impl KeymapTable {
    /// Builds a table from raw X11 `GetKeyboardMapping` and `GetModifierMapping` replies.
    pub fn from_x11_tables(
        min_keycode: X11Keycode,
        max_keycode: X11Keycode,
        keysyms_per_keycode: u8,
        keysyms: Vec<u32>,
        keycodes_per_modifier: usize,
        modifier_keycodes_flat: &[X11Keycode],
    ) -> Self {
        let mut modifier_rows: [Vec<X11Keycode>; 8] = Default::default();
        let mut modifier_keycodes = BTreeSet::new();
        for (row_idx, row) in modifier_rows.iter_mut().enumerate() {
            let start = row_idx.saturating_mul(keycodes_per_modifier);
            let Some(slice) =
                modifier_keycodes_flat.get(start..start.saturating_add(keycodes_per_modifier))
            else {
                break;
            };
            for &code in slice {
                if code != 0 {
                    row.push(code);
                    modifier_keycodes.insert(code);
                }
            }
        }

        let mut table = Self {
            min_keycode,
            max_keycode,
            keysyms_per_keycode: keysyms_per_keycode.max(1),
            keysyms,
            modifier_rows,
            modifier_keycodes,
            lock_modifier_keycodes: BTreeSet::new(),
        };

        let mut lock_keys = BTreeSet::new();
        for &code in &table.modifier_rows[1] {
            lock_keys.insert(code);
        }
        for row in &table.modifier_rows[3..] {
            let is_lock_row = row.iter().any(|&code| {
                table.row(code).is_some_and(|syms| {
                    syms.contains(&keysym::NUM_LOCK) || syms.contains(&keysym::SCROLL_LOCK)
                })
            });
            if is_lock_row {
                for &code in row {
                    lock_keys.insert(code);
                }
            }
        }
        table.lock_modifier_keycodes = lock_keys;
        table
    }

    pub fn keysyms_per_keycode(&self) -> u8 {
        self.keysyms_per_keycode
    }

    pub fn row(&self, keycode: X11Keycode) -> Option<&[u32]> {
        if keycode < self.min_keycode || keycode > self.max_keycode {
            return None;
        }
        let width = usize::from(self.keysyms_per_keycode);
        let start = usize::from(keycode - self.min_keycode).checked_mul(width)?;
        let end = start.checked_add(width)?;
        self.keysyms.get(start..end)
    }

    /// Physical keycode that acts as Shift, falling back to evdev `LEFT_SHIFT`.
    pub fn shift_keycode(&self) -> X11Keycode {
        self.modifier_rows[0]
            .first()
            .copied()
            .unwrap_or(kc::LEFT_SHIFT)
    }

    /// Physical keycode that acts as Control, falling back to evdev `LEFT_CONTROL`.
    pub fn control_keycode(&self) -> X11Keycode {
        self.modifier_rows[2]
            .first()
            .copied()
            .unwrap_or(kc::LEFT_CONTROL)
    }

    /// Physical keycode carrying `v` / `V` in Group 1 of the current layout, falling back to
    /// the standard US evdev `v` keycode.
    pub fn paste_v_keycode(&self) -> X11Keycode {
        self.find_keysym_in_group1(keysym::V_LOWER)
            .or_else(|| self.find_keysym_in_group1(keysym::V_UPPER))
            .map(|(code, _)| code)
            .unwrap_or_else(|| crate::x11::keys_data::character_keycode('v').unwrap_or(kc::SPACE))
    }

    /// Physical keycode carrying `Insert` in Group 1 of the current layout, falling back to
    /// standard evdev `INSERT`.
    pub fn paste_insert_keycode(&self) -> X11Keycode {
        self.find_keysym_in_group1(keysym::INSERT)
            .map(|(code, _)| code)
            .unwrap_or(kc::INSERT)
    }

    /// Physical keycode carrying `BackSpace`, falling back to evdev `BACKSPACE`.
    pub fn backspace_keycode(&self) -> X11Keycode {
        self.find_keysym_in_group1(keysym::BACKSPACE)
            .map(|(code, _)| code)
            .unwrap_or(kc::BACKSPACE)
    }

    /// All non-lock modifier keycodes (Shift, Control, Mod1..Mod5 except Num/Scroll Lock) that
    /// are currently held down in `keymap_bits` (the 32-byte reply of `QueryKeymap`), excluding
    /// any modifier row listed in `keep_mod_mask`.
    pub fn held_interfering_modifiers(
        &self,
        keymap_bits: &[u8],
        keep_mod_mask: ModBits,
    ) -> Vec<X11Keycode> {
        let mut held = Vec::new();
        for (row_idx, row) in self.modifier_rows.iter().enumerate() {
            let bit: ModBits = 1u16 << row_idx;
            if bit == mod_bits::LOCK || (keep_mod_mask & bit) != 0 {
                continue;
            }
            for &code in row {
                if self.lock_modifier_keycodes.contains(&code) {
                    continue;
                }
                if is_keycode_down(keymap_bits, code) && !held.contains(&code) {
                    held.push(code);
                }
            }
        }
        held
    }

    /// Whether any Shift modifier keycode is currently held in `keymap_bits`.
    pub fn is_shift_held(&self, keymap_bits: &[u8]) -> bool {
        self.modifier_rows[0]
            .iter()
            .any(|&code| is_keycode_down(keymap_bits, code))
    }

    /// Whether any Control modifier keycode is currently held in `keymap_bits`.
    pub fn is_control_held(&self, keymap_bits: &[u8]) -> bool {
        self.modifier_rows[2]
            .iter()
            .any(|&code| is_keycode_down(keymap_bits, code))
    }

    /// Plans interfering modifier release, chord modifiers to press, and main keycode to tap for
    /// `shortcut` given the current `QueryKeymap` bitmask.
    pub fn plan_paste(
        &self,
        shortcut: dictation_types::PasteShortcut,
        keymap_bits: &[u8],
    ) -> PastePlan {
        plan_paste(self, shortcut, keymap_bits)
    }

    /// Looks up a single keysym in Group 1 (`col 0` unshifted, `col 1` shifted), respecting
    /// X11's implicit lowercase-to-uppercase shift rule when `col 1 == NoSymbol`.
    pub fn lookup_group1(&self, target: u32, caps_lock_active: bool) -> Option<KeyStroke> {
        let (keycode, base_shift) = self.find_keysym_in_group1(target)?;
        let shift = if caps_lock_active && self.is_caps_affected(keycode) {
            !base_shift
        } else {
            base_shift
        };
        Some(KeyStroke { keycode, shift })
    }

    fn find_keysym_in_group1(&self, target: u32) -> Option<(X11Keycode, bool)> {
        if target == keysym::NO_SYMBOL {
            return None;
        }
        for code in self.min_keycode..=self.max_keycode {
            if self.modifier_keycodes.contains(&code) {
                continue;
            }
            let Some(row) = self.row(code) else {
                continue;
            };
            if row.first().copied() == Some(target) {
                return Some((code, false));
            }
        }
        for code in self.min_keycode..=self.max_keycode {
            if self.modifier_keycodes.contains(&code) {
                continue;
            }
            let Some(row) = self.row(code) else {
                continue;
            };
            let col0 = row.first().copied().unwrap_or(keysym::NO_SYMBOL);
            let col1 = row.get(1).copied().unwrap_or(keysym::NO_SYMBOL);
            if col1 == target {
                return Some((code, true));
            }
            if col1 == keysym::NO_SYMBOL && uppercase_of(col0) == Some(target) {
                return Some((code, true));
            }
        }
        None
    }

    fn is_caps_affected(&self, keycode: X11Keycode) -> bool {
        let Some(row) = self.row(keycode) else {
            return false;
        };
        let col0 = row.first().copied().unwrap_or(keysym::NO_SYMBOL);
        let col1 = row.get(1).copied().unwrap_or(keysym::NO_SYMBOL);
        let Some(upper) = uppercase_of(col0) else {
            return false;
        };
        col1 == keysym::NO_SYMBOL || col1 == upper
    }

    /// Candidate keycodes usable for temporary `ChangeKeyboardMapping` slots, ordered from
    /// highest to lowest keycode with completely empty (all `NoSymbol`) slots first.
    pub fn scratch_candidates(&self) -> Vec<X11Keycode> {
        let mut empty = Vec::new();
        let mut fallback = Vec::new();
        let reserved = [
            self.backspace_keycode(),
            kc::ESCAPE,
            kc::RETURN,
            kc::TAB,
            kc::SPACE,
        ];
        for code in (self.min_keycode..=self.max_keycode).rev() {
            if self.modifier_keycodes.contains(&code) || reserved.contains(&code) {
                continue;
            }
            let Some(row) = self.row(code) else {
                continue;
            };
            if row.iter().all(|&sym| sym == keysym::NO_SYMBOL) {
                empty.push(code);
            } else {
                fallback.push(code);
            }
        }
        if !empty.is_empty() { empty } else { fallback }
    }

    /// Plans one or more [`TypingBatch`]es to type `text`.
    ///
    /// Characters available directly in the active keyboard layout (when `active_group == 0`)
    /// are mapped without touching the keyboard map. Missing characters (for example CJK, emoji,
    /// accented letters absent from the layout, and newlines mapped to `XK_Linefeed`) are
    /// assigned distinct temporary keycodes from [`Self::scratch_candidates`], splitting into
    /// multiple batches only when unique missing symbols exceed available scratch slots.
    pub fn plan_typing(
        &self,
        text: &str,
        caps_lock_active: bool,
        active_group: u8,
    ) -> Result<Vec<TypingBatch>, &'static str> {
        let symbols = text_to_keysyms(text);
        if symbols.is_empty() {
            return Ok(Vec::new());
        }
        let candidates = self.scratch_candidates();

        let mut batches = Vec::new();
        let mut current_slots: Vec<TempSlot> = Vec::new();
        let mut assigned: BTreeMap<u32, X11Keycode> = BTreeMap::new();
        let mut current_strokes: Vec<KeyStroke> = Vec::new();

        for sym in symbols {
            let direct = if active_group == 0 {
                self.lookup_group1(sym, caps_lock_active)
            } else {
                None
            };
            if let Some(stroke) = direct {
                current_strokes.push(stroke);
                continue;
            }
            if let Some(&code) = assigned.get(&sym) {
                current_strokes.push(KeyStroke {
                    keycode: code,
                    shift: false,
                });
                continue;
            }
            if current_slots.len() >= candidates.len() {
                if candidates.is_empty() {
                    return Err("no unused X11 keycodes are available for temporary typing");
                }
                batches.push(TypingBatch {
                    temp_slots: std::mem::take(&mut current_slots),
                    strokes: std::mem::take(&mut current_strokes),
                });
                assigned.clear();
            }
            let code = candidates[current_slots.len()];
            let original_row = self
                .row(code)
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| vec![keysym::NO_SYMBOL; usize::from(self.keysyms_per_keycode)]);
            current_slots.push(TempSlot {
                keycode: code,
                keysym: sym,
                original_row,
            });
            assigned.insert(sym, code);
            current_strokes.push(KeyStroke {
                keycode: code,
                shift: false,
            });
        }

        if !current_strokes.is_empty() {
            batches.push(TypingBatch {
                temp_slots: current_slots,
                strokes: current_strokes,
            });
        }
        Ok(batches)
    }

    /// Builds minimal contiguous `ChangeKeyboardMapping` requests to apply `slots`.
    ///
    /// Filling every column of the temporary keycode row with the same target keysym guarantees
    /// that active XKB groups (Group 1..4) and lock states all resolve to the intended symbol.
    pub fn apply_patches(&self, slots: &[TempSlot]) -> Vec<KeymapPatch> {
        let width = usize::from(self.keysyms_per_keycode);
        let mut rows: BTreeMap<X11Keycode, Vec<u32>> = BTreeMap::new();
        for slot in slots {
            rows.insert(slot.keycode, vec![slot.keysym; width]);
        }
        coalesce_patches(&rows, self.keysyms_per_keycode)
    }

    /// Builds minimal contiguous `ChangeKeyboardMapping` requests to restore `slots` back to
    /// their exact original rows.
    pub fn restore_patches(&self, slots: &[TempSlot]) -> Vec<KeymapPatch> {
        let width = usize::from(self.keysyms_per_keycode);
        let mut rows: BTreeMap<X11Keycode, Vec<u32>> = BTreeMap::new();
        for slot in slots {
            let mut row = slot.original_row.clone();
            row.resize(width, keysym::NO_SYMBOL);
            rows.insert(slot.keycode, row);
        }
        coalesce_patches(&rows, self.keysyms_per_keycode)
    }
}

fn coalesce_patches(
    rows: &BTreeMap<X11Keycode, Vec<u32>>,
    keysyms_per_keycode: u8,
) -> Vec<KeymapPatch> {
    let mut patches = Vec::new();
    let mut iter = rows.iter();
    let Some((&first, first_row)) = iter.next() else {
        return patches;
    };
    let mut patch = KeymapPatch {
        first_keycode: first,
        keycode_count: 1,
        keysyms_per_keycode,
        keysyms: first_row.clone(),
    };
    let mut prev = first;
    for (&code, row) in iter {
        if code == prev.saturating_add(1) && patch.keycode_count < u8::MAX {
            patch.keycode_count += 1;
            patch.keysyms.extend_from_slice(row);
        } else {
            patches.push(patch);
            patch = KeymapPatch {
                first_keycode: code,
                keycode_count: 1,
                keysyms_per_keycode,
                keysyms: row.clone(),
            };
        }
        prev = code;
    }
    patches.push(patch);
    patches
}

pub use crate::keysym::{char_to_keysym, text_to_keysyms};

/// Extracts the XKB active group index (0..=3) from an X11 `KeyButMask` / pointer state mask
/// (encoded in bits 13..=14 by the XKB protocol).
pub fn active_group_from_state(state_mask: u16) -> u8 {
    ((state_mask >> 13) & 0x3) as u8
}

pub(crate) fn is_keycode_down(keymap_bits: &[u8], keycode: X11Keycode) -> bool {
    let byte = usize::from(keycode / 8);
    let bit = 1u8 << (keycode % 8);
    keymap_bits.get(byte).is_some_and(|&mask| mask & bit != 0)
}

fn uppercase_of(sym: u32) -> Option<u32> {
    if (keysym::LATIN_LOWER_A..=keysym::LATIN_LOWER_Z).contains(&sym)
        || (keysym::LATIN1_LOWER_AGRAVE..=keysym::LATIN1_LOWER_ODIAERESIS).contains(&sym)
        || (keysym::LATIN1_LOWER_OSLASH..=keysym::LATIN1_LOWER_THORN).contains(&sym)
    {
        Some(sym - keysym::LATIN_CASE_OFFSET)
    } else {
        None
    }
}
