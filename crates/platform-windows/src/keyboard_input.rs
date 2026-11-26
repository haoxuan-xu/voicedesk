//! Pure planning of synthetic Win32 keyboard input sequences so modifier release, menu masking,
//! paste chords, backspaces, and Unicode UTF-16 packets are testable on every operating system.

use dictation_types::PasteShortcut;

use crate::keys::{VirtualKey, vk};

/// All sided modifier virtual-key codes that can interfere with synthetic keystrokes when held.
pub const ALL_MODIFIER_VKS: &[VirtualKey] = &[
    vk::LEFT_SHIFT,
    vk::RIGHT_SHIFT,
    vk::LEFT_CONTROL,
    vk::RIGHT_CONTROL,
    vk::LEFT_ALT,
    vk::RIGHT_ALT,
    vk::LEFT_WIN,
    vk::RIGHT_WIN,
];

/// A single planned keyboard event to be translated into a Win32 `INPUT` struct.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlannedKey {
    VirtualKeyDown { key: VirtualKey, extended: bool },
    VirtualKeyUp { key: VirtualKey, extended: bool },
    UnicodeDown(u16),
    UnicodeUp(u16),
}

pub fn is_extended_modifier(key: VirtualKey) -> bool {
    matches!(
        key,
        vk::RIGHT_CONTROL | vk::RIGHT_ALT | vk::LEFT_WIN | vk::RIGHT_WIN
    )
}

fn needs_menu_mask(key: VirtualKey) -> bool {
    matches!(
        key,
        vk::LEFT_ALT | vk::RIGHT_ALT | vk::LEFT_WIN | vk::RIGHT_WIN
    )
}

/// Releases every modifier in `held_modifiers`, injecting an unassigned-key (`0xFF`) mask before
/// releasing Win or Alt so Windows does not open the Start menu or focus the window's menu bar.
fn push_release_modifiers(out: &mut Vec<PlannedKey>, held_modifiers: &[VirtualKey]) {
    if held_modifiers.is_empty() {
        return;
    }
    if held_modifiers.iter().copied().any(needs_menu_mask) {
        out.push(PlannedKey::VirtualKeyDown {
            key: vk::UNASSIGNED_MASK,
            extended: false,
        });
        out.push(PlannedKey::VirtualKeyUp {
            key: vk::UNASSIGNED_MASK,
            extended: false,
        });
    }
    for &key in held_modifiers {
        out.push(PlannedKey::VirtualKeyUp {
            key,
            extended: is_extended_modifier(key),
        });
    }
}

/// Plans a clean paste sequence for `shortcut` after releasing any currently held modifiers so a
/// held Shift/Alt/Win/Ctrl cannot turn the paste into another shortcut.
pub fn plan_paste(shortcut: PasteShortcut, held_modifiers: &[VirtualKey]) -> Vec<PlannedKey> {
    let mut plan = Vec::new();
    push_release_modifiers(&mut plan, held_modifiers);
    match shortcut {
        PasteShortcut::Standard => {
            plan.push(PlannedKey::VirtualKeyDown {
                key: vk::LEFT_CONTROL,
                extended: false,
            });
            plan.push(PlannedKey::VirtualKeyDown {
                key: vk::V,
                extended: false,
            });
            plan.push(PlannedKey::VirtualKeyUp {
                key: vk::V,
                extended: false,
            });
            plan.push(PlannedKey::VirtualKeyUp {
                key: vk::LEFT_CONTROL,
                extended: false,
            });
        }
        PasteShortcut::CtrlShiftV => {
            plan.push(PlannedKey::VirtualKeyDown {
                key: vk::LEFT_CONTROL,
                extended: false,
            });
            plan.push(PlannedKey::VirtualKeyDown {
                key: vk::LEFT_SHIFT,
                extended: false,
            });
            plan.push(PlannedKey::VirtualKeyDown {
                key: vk::V,
                extended: false,
            });
            plan.push(PlannedKey::VirtualKeyUp {
                key: vk::V,
                extended: false,
            });
            plan.push(PlannedKey::VirtualKeyUp {
                key: vk::LEFT_SHIFT,
                extended: false,
            });
            plan.push(PlannedKey::VirtualKeyUp {
                key: vk::LEFT_CONTROL,
                extended: false,
            });
        }
        PasteShortcut::ShiftInsert => {
            plan.push(PlannedKey::VirtualKeyDown {
                key: vk::LEFT_SHIFT,
                extended: false,
            });
            plan.push(PlannedKey::VirtualKeyDown {
                key: vk::INSERT,
                extended: true,
            });
            plan.push(PlannedKey::VirtualKeyUp {
                key: vk::INSERT,
                extended: true,
            });
            plan.push(PlannedKey::VirtualKeyUp {
                key: vk::LEFT_SHIFT,
                extended: false,
            });
        }
    }
    plan
}

/// Plans a single Backspace keystroke after releasing any held modifiers (for example, while the
/// user holds a push-to-talk modifier during live updates) so Ctrl+Backspace or Alt+Backspace
/// never fires.
pub fn plan_backspace(held_modifiers: &[VirtualKey]) -> Vec<PlannedKey> {
    let mut plan = Vec::new();
    push_release_modifiers(&mut plan, held_modifiers);
    plan.push(PlannedKey::VirtualKeyDown {
        key: vk::BACKSPACE,
        extended: false,
    });
    plan.push(PlannedKey::VirtualKeyUp {
        key: vk::BACKSPACE,
        extended: false,
    });
    plan
}

/// Plans `KEYEVENTF_UNICODE` down/up pairs for each UTF-16 code unit in `units` (including CJK,
/// combining marks, surrogate-pair emoji, and newline characters verbatim) after releasing any
/// held modifiers.
pub fn plan_unicode_units(units: &[u16], held_modifiers: &[VirtualKey]) -> Vec<PlannedKey> {
    if units.is_empty() {
        return Vec::new();
    }
    let mut plan = Vec::with_capacity(held_modifiers.len() + 2 + units.len() * 2);
    push_release_modifiers(&mut plan, held_modifiers);
    for &unit in units {
        plan.push(PlannedKey::UnicodeDown(unit));
        plan.push(PlannedKey::UnicodeUp(unit));
    }
    plan
}
