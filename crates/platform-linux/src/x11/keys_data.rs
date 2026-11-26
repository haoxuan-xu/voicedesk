//! X11 evdev keycodes, mouse button numbers, modifier mask bits and keysyms fixed by the
//! Linux input and X11 specifications: a reference table, not configuration.

/// Physical X11 evdev keycode (`evdev + 8`), invariant across keyboard layouts.
pub type X11Keycode = u8;

/// X11 pointer button number (1-based).
pub type X11Button = u8;

/// X11 core modifier bitmask (`Shift`, `Lock`, `Control`, `Mod1`..`Mod5`).
pub type ModBits = u16;

/// Standard Linux X11 evdev keycodes (`evdev scancode + 8`).
pub mod kc {
    use super::X11Keycode;

    pub const ESCAPE: X11Keycode = 9;
    pub const BACKSPACE: X11Keycode = 22;
    pub const TAB: X11Keycode = 23;
    pub const RETURN: X11Keycode = 36;
    pub const LEFT_CONTROL: X11Keycode = 37;
    pub const LEFT_SHIFT: X11Keycode = 50;
    pub const RIGHT_SHIFT: X11Keycode = 62;
    pub const LEFT_ALT: X11Keycode = 64;
    pub const SPACE: X11Keycode = 65;
    pub const CAPS_LOCK: X11Keycode = 66;
    pub const NUM_LOCK: X11Keycode = 77;
    pub const SCROLL_LOCK: X11Keycode = 78;
    pub const RIGHT_CONTROL: X11Keycode = 105;
    pub const PRINT_SCREEN: X11Keycode = 107;
    pub const RIGHT_ALT: X11Keycode = 108;
    pub const HOME: X11Keycode = 110;
    pub const ARROW_UP: X11Keycode = 111;
    pub const PAGE_UP: X11Keycode = 112;
    pub const ARROW_LEFT: X11Keycode = 113;
    pub const ARROW_RIGHT: X11Keycode = 114;
    pub const END: X11Keycode = 115;
    pub const ARROW_DOWN: X11Keycode = 116;
    pub const PAGE_DOWN: X11Keycode = 117;
    pub const INSERT: X11Keycode = 118;
    pub const DELETE: X11Keycode = 119;
    pub const PAUSE: X11Keycode = 127;
    pub const LEFT_META: X11Keycode = 133;
    pub const RIGHT_META: X11Keycode = 134;
    pub const CONTEXT_MENU: X11Keycode = 135;
    pub const HELP: X11Keycode = 146;
}

/// X11 pointer button numbers.
pub mod button {
    use super::X11Button;

    pub const LEFT: X11Button = 1;
    pub const MIDDLE: X11Button = 2;
    pub const RIGHT: X11Button = 3;
    pub const SCROLL_UP: X11Button = 4;
    pub const SCROLL_DOWN: X11Button = 5;
    pub const SCROLL_LEFT: X11Button = 6;
    pub const SCROLL_RIGHT: X11Button = 7;
    pub const SIDE_BACK: X11Button = 8;
    pub const SIDE_FORWARD: X11Button = 9;
}

/// X11 core modifier bitmask constants (`xproto::ModMask` values).
pub mod mod_bits {
    use super::ModBits;

    pub const NONE: ModBits = 0;
    pub const SHIFT: ModBits = 1 << 0;
    pub const LOCK: ModBits = 1 << 1;
    pub const CONTROL: ModBits = 1 << 2;
    pub const MOD1: ModBits = 1 << 3;
    pub const MOD2: ModBits = 1 << 4;
    pub const MOD3: ModBits = 1 << 5;
    pub const MOD4: ModBits = 1 << 6;
    pub const MOD5: ModBits = 1 << 7;
}

/// X11 keysyms fixed by the X11 KeySym specification.
pub use crate::keysym;

const CHARACTER_KEYCODES: &[(char, X11Keycode)] = &[
    ('1', 10),
    ('2', 11),
    ('3', 12),
    ('4', 13),
    ('5', 14),
    ('6', 15),
    ('7', 16),
    ('8', 17),
    ('9', 18),
    ('0', 19),
    ('-', 20),
    ('=', 21),
    ('q', 24),
    ('w', 25),
    ('e', 26),
    ('r', 27),
    ('t', 28),
    ('y', 29),
    ('u', 30),
    ('i', 31),
    ('o', 32),
    ('p', 33),
    ('[', 34),
    (']', 35),
    ('a', 38),
    ('s', 39),
    ('d', 40),
    ('f', 41),
    ('g', 42),
    ('h', 43),
    ('j', 44),
    ('k', 45),
    ('l', 46),
    (';', 47),
    ('\'', 48),
    ('`', 49),
    ('\\', 51),
    ('z', 52),
    ('x', 53),
    ('c', 54),
    ('v', 55),
    ('b', 56),
    ('n', 57),
    ('m', 58),
    (',', 59),
    ('.', 60),
    ('/', 61),
];

pub(crate) fn character_keycode(ch: char) -> Option<X11Keycode> {
    CHARACTER_KEYCODES
        .iter()
        .find(|(mapped, _)| *mapped == ch)
        .map(|(_, keycode)| *keycode)
}

pub(crate) fn character_of_keycode(keycode: X11Keycode) -> Option<char> {
    CHARACTER_KEYCODES
        .iter()
        .find(|(_, mapped)| *mapped == keycode)
        .map(|(ch, _)| *ch)
}

/// F1 to F24 in order.
const FUNCTION_KEYS: [X11Keycode; 24] = [
    67, 68, 69, 70, 71, 72, 73, 74, 75, 76, 95, 96, 191, 192, 193, 194, 195, 196, 197, 198, 199,
    200, 201, 202,
];

pub(crate) fn function_keycode(number: u8) -> Option<X11Keycode> {
    FUNCTION_KEYS
        .get(usize::from(number).checked_sub(1)?)
        .copied()
}

pub(crate) fn function_key_number(keycode: X11Keycode) -> Option<u8> {
    FUNCTION_KEYS
        .iter()
        .position(|&code| code == keycode)
        .and_then(|index| u8::try_from(index + 1).ok())
}

const NAMED_KEYCODES: &[(&str, X11Keycode)] = &[
    ("Backspace", kc::BACKSPACE),
    ("Delete", kc::DELETE),
    ("Insert", kc::INSERT),
    ("Home", kc::HOME),
    ("End", kc::END),
    ("PageUp", kc::PAGE_UP),
    ("PageDown", kc::PAGE_DOWN),
    ("ArrowLeft", kc::ARROW_LEFT),
    ("ArrowRight", kc::ARROW_RIGHT),
    ("ArrowUp", kc::ARROW_UP),
    ("ArrowDown", kc::ARROW_DOWN),
    ("PrintScreen", kc::PRINT_SCREEN),
    ("ScrollLock", kc::SCROLL_LOCK),
    ("Pause", kc::PAUSE),
    ("ContextMenu", kc::CONTEXT_MENU),
    ("Help", kc::HELP),
];

pub(crate) fn named_keycode(name: &str) -> Option<X11Keycode> {
    NAMED_KEYCODES
        .iter()
        .find(|(mapped, _)| *mapped == name)
        .map(|(_, keycode)| *keycode)
}

pub(crate) fn named_of_keycode(keycode: X11Keycode) -> Option<&'static str> {
    NAMED_KEYCODES
        .iter()
        .find(|(_, mapped)| *mapped == keycode)
        .map(|(name, _)| *name)
}
