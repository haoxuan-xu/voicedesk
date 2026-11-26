use dictation_types::{KeyCode, ModifierKey};

use crate::input::MouseButton;
pub use crate::keys_data::{VirtualKey, scan, vk};
use crate::keys_data::{character_key, character_of_key, function_key, function_key_number};

/// Each sided modifier paired with its Windows virtual-key code.
pub(crate) const SIDED_MODIFIERS: &[(ModifierKey, VirtualKey)] = &[
    (ModifierKey::LeftShift, vk::LEFT_SHIFT),
    (ModifierKey::RightShift, vk::RIGHT_SHIFT),
    (ModifierKey::LeftControl, vk::LEFT_CONTROL),
    (ModifierKey::RightControl, vk::RIGHT_CONTROL),
    (ModifierKey::LeftAlt, vk::LEFT_ALT),
    (ModifierKey::RightAlt, vk::RIGHT_ALT),
    (ModifierKey::LeftMeta, vk::LEFT_WIN),
    (ModifierKey::RightMeta, vk::RIGHT_WIN),
];

/// Sided modifiers only; Caps Lock is handled as its own trigger.
pub(crate) fn modifier_of_key(key: VirtualKey) -> Option<ModifierKey> {
    SIDED_MODIFIERS
        .iter()
        .find(|(_, code)| *code == key)
        .map(|(modifier, _)| *modifier)
}

/// Win and Alt trigger the Start menu or foreground menu bar when released without an
/// intervening non-swallowed key event.
pub(crate) fn is_menu_modifier(modifier: ModifierKey) -> bool {
    matches!(
        modifier,
        ModifierKey::LeftMeta
            | ModifierKey::RightMeta
            | ModifierKey::LeftAlt
            | ModifierKey::RightAlt
    )
}

pub(crate) fn mouse_button_of_modifier(modifier: ModifierKey) -> Option<MouseButton> {
    match modifier {
        ModifierKey::MouseSideBack => Some(MouseButton::SideBack),
        ModifierKey::MouseSideForward => Some(MouseButton::SideForward),
        _ => None,
    }
}

/// The virtual-key code passed to `GetAsyncKeyState` to query whether `button` is held.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn mouse_button_vk(button: MouseButton) -> VirtualKey {
    match button {
        MouseButton::Left => vk::MOUSE_LEFT,
        MouseButton::Right => vk::MOUSE_RIGHT,
        MouseButton::Middle => vk::MOUSE_MIDDLE,
        MouseButton::SideBack => vk::MOUSE_SIDE_BACK,
        MouseButton::SideForward => vk::MOUSE_SIDE_FORWARD,
    }
}

/// Maps a cross-platform `KeyCode` to its Windows virtual-key code.
pub fn virtual_key(key: &KeyCode) -> Option<VirtualKey> {
    match key {
        KeyCode::Space => Some(vk::SPACE),
        KeyCode::Escape => Some(vk::ESCAPE),
        KeyCode::Return => Some(vk::RETURN),
        KeyCode::Tab => Some(vk::TAB),
        KeyCode::Character(ch) => character_key(ch.to_ascii_lowercase()),
        KeyCode::Function(number) => function_key(*number),
        KeyCode::Named(name) => named_key(name),
    }
}

/// Inverse of [`virtual_key`]: maps a Windows virtual-key code back to its cross-platform `KeyCode`.
pub fn key_code_of(key: VirtualKey) -> Option<KeyCode> {
    match key {
        vk::SPACE => Some(KeyCode::Space),
        vk::ESCAPE => Some(KeyCode::Escape),
        vk::RETURN => Some(KeyCode::Return),
        vk::TAB => Some(KeyCode::Tab),
        vk::BACKSPACE => Some(KeyCode::Named("Backspace".to_owned())),
        vk::DELETE => Some(KeyCode::Named("Delete".to_owned())),
        vk::INSERT => Some(KeyCode::Named("Insert".to_owned())),
        vk::HOME => Some(KeyCode::Named("Home".to_owned())),
        vk::END => Some(KeyCode::Named("End".to_owned())),
        vk::PAGE_UP => Some(KeyCode::Named("PageUp".to_owned())),
        vk::PAGE_DOWN => Some(KeyCode::Named("PageDown".to_owned())),
        vk::LEFT_ARROW => Some(KeyCode::Named("ArrowLeft".to_owned())),
        vk::RIGHT_ARROW => Some(KeyCode::Named("ArrowRight".to_owned())),
        vk::UP_ARROW => Some(KeyCode::Named("ArrowUp".to_owned())),
        vk::DOWN_ARROW => Some(KeyCode::Named("ArrowDown".to_owned())),
        vk::PRINT_SCREEN => Some(KeyCode::Named("PrintScreen".to_owned())),
        vk::SCROLL_LOCK => Some(KeyCode::Named("ScrollLock".to_owned())),
        vk::PAUSE => Some(KeyCode::Named("Pause".to_owned())),
        vk::CONTEXT_MENU => Some(KeyCode::Named("ContextMenu".to_owned())),
        vk::HELP => Some(KeyCode::Named("Help".to_owned())),
        other => {
            if let Some(ch) = character_of_key(other) {
                Some(KeyCode::Character(ch))
            } else {
                function_key_number(other).map(KeyCode::Function)
            }
        }
    }
}

fn named_key(name: &str) -> Option<VirtualKey> {
    Some(match name {
        "Backspace" => vk::BACKSPACE,
        "Delete" => vk::DELETE,
        "Insert" => vk::INSERT,
        "Home" => vk::HOME,
        "End" => vk::END,
        "PageUp" => vk::PAGE_UP,
        "PageDown" => vk::PAGE_DOWN,
        "ArrowLeft" => vk::LEFT_ARROW,
        "ArrowRight" => vk::RIGHT_ARROW,
        "ArrowUp" => vk::UP_ARROW,
        "ArrowDown" => vk::DOWN_ARROW,
        "PrintScreen" => vk::PRINT_SCREEN,
        "ScrollLock" => vk::SCROLL_LOCK,
        "Pause" => vk::PAUSE,
        "ContextMenu" => vk::CONTEXT_MENU,
        "Help" => vk::HELP,
        _ => return None,
    })
}

/// Normalises a raw low-level hook virtual-key code to a sided key code and filters synthetic
/// non-keys that should never enter the matcher (such as AltGr's fake Left Control or `0xFF`).
pub fn normalize_virtual_key(vk_code: u32, scan_code: u32, extended: bool) -> Option<VirtualKey> {
    let raw = u16::try_from(vk_code).ok()?;
    if raw == 0 || raw == vk::UNASSIGNED_MASK {
        return None;
    }
    let normalized = match raw {
        vk::SHIFT => {
            if scan_code == scan::RIGHT_SHIFT {
                vk::RIGHT_SHIFT
            } else {
                vk::LEFT_SHIFT
            }
        }
        vk::CONTROL => {
            if extended {
                vk::RIGHT_CONTROL
            } else {
                vk::LEFT_CONTROL
            }
        }
        vk::MENU => {
            if extended {
                vk::RIGHT_ALT
            } else {
                vk::LEFT_ALT
            }
        }
        other => other,
    };
    if normalized == vk::LEFT_CONTROL && scan_code == scan::ALTGR_FAKE_LEFT_CONTROL {
        return None;
    }
    Some(normalized)
}
