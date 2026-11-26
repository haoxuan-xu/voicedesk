use dictation_types::{KeyCode, ModifierKey};

pub use crate::x11::keys_data::{ModBits, X11Button, X11Keycode, button, kc, keysym, mod_bits};
use crate::x11::keys_data::{
    character_keycode, character_of_keycode, function_key_number, function_keycode, named_keycode,
    named_of_keycode,
};

/// Physical keycode for a platform-neutral key, using US ANSI positions under Linux evdev.
pub fn keycode_of(key: &KeyCode) -> Option<X11Keycode> {
    match key {
        KeyCode::Space => Some(kc::SPACE),
        KeyCode::Escape => Some(kc::ESCAPE),
        KeyCode::Return => Some(kc::RETURN),
        KeyCode::Tab => Some(kc::TAB),
        KeyCode::Character(ch) => character_keycode(ch.to_ascii_lowercase()),
        KeyCode::Function(number) => function_keycode(*number),
        KeyCode::Named(name) => named_keycode(name),
    }
}

/// Inverse of [`keycode_of`]: maps a physical X11 evdev keycode back to its cross-platform `KeyCode`.
pub fn key_code_of(keycode: X11Keycode) -> Option<KeyCode> {
    match keycode {
        kc::SPACE => Some(KeyCode::Space),
        kc::ESCAPE => Some(KeyCode::Escape),
        kc::RETURN => Some(KeyCode::Return),
        kc::TAB => Some(KeyCode::Tab),
        other => {
            if let Some(ch) = character_of_keycode(other) {
                Some(KeyCode::Character(ch))
            } else if let Some(number) = function_key_number(other) {
                Some(KeyCode::Function(number))
            } else {
                named_of_keycode(other).map(|name| KeyCode::Named(name.to_owned()))
            }
        }
    }
}

/// The left/right modifier represented by a physical X11 keycode. Excludes Caps Lock, which
/// toggles a lock state rather than acting as a held combination modifier.
pub fn sided_modifier_of_keycode(keycode: X11Keycode) -> Option<ModifierKey> {
    Some(match keycode {
        kc::LEFT_SHIFT => ModifierKey::LeftShift,
        kc::RIGHT_SHIFT => ModifierKey::RightShift,
        kc::LEFT_CONTROL => ModifierKey::LeftControl,
        kc::RIGHT_CONTROL => ModifierKey::RightControl,
        kc::LEFT_ALT => ModifierKey::LeftAlt,
        kc::RIGHT_ALT => ModifierKey::RightAlt,
        kc::LEFT_META => ModifierKey::LeftMeta,
        kc::RIGHT_META => ModifierKey::RightMeta,
        _ => return None,
    })
}

/// Physical X11 keycode for a left/right modifier or Caps Lock.
pub fn keycode_of_modifier(modifier: ModifierKey) -> Option<X11Keycode> {
    Some(match modifier {
        ModifierKey::LeftShift => kc::LEFT_SHIFT,
        ModifierKey::RightShift => kc::RIGHT_SHIFT,
        ModifierKey::LeftControl => kc::LEFT_CONTROL,
        ModifierKey::RightControl => kc::RIGHT_CONTROL,
        ModifierKey::LeftAlt => kc::LEFT_ALT,
        ModifierKey::RightAlt => kc::RIGHT_ALT,
        ModifierKey::LeftMeta => kc::LEFT_META,
        ModifierKey::RightMeta => kc::RIGHT_META,
        ModifierKey::CapsLock => kc::CAPS_LOCK,
        ModifierKey::Fn | ModifierKey::MouseSideBack | ModifierKey::MouseSideForward => {
            return None;
        }
    })
}

pub fn mouse_button_of(modifier: ModifierKey) -> Option<X11Button> {
    match modifier {
        ModifierKey::MouseSideBack => Some(button::SIDE_BACK),
        ModifierKey::MouseSideForward => Some(button::SIDE_FORWARD),
        _ => None,
    }
}

/// X11 encodes vertical and horizontal wheel ticks as pointer buttons 4 through 7.
pub fn is_scroll_button(btn: X11Button) -> bool {
    matches!(
        btn,
        button::SCROLL_UP | button::SCROLL_DOWN | button::SCROLL_LEFT | button::SCROLL_RIGHT
    )
}

/// Main pointer buttons whose holds block lone modifiers and whose clicks interrupt them.
pub(crate) const MAIN_BUTTONS: [X11Button; 3] = [button::LEFT, button::MIDDLE, button::RIGHT];
