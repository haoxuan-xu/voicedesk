//! Virtual-key codes and scan codes fixed by Windows (WinUser.h and keyboard scan-code tables):
//! a reference table, not configuration.

/// A Windows virtual-key code (`VIRTUAL_KEY`).
pub type VirtualKey = u16;

pub mod vk {
    use super::VirtualKey;

    pub const MOUSE_LEFT: VirtualKey = 0x01;
    pub const MOUSE_RIGHT: VirtualKey = 0x02;
    pub const MOUSE_MIDDLE: VirtualKey = 0x04;
    pub const MOUSE_SIDE_BACK: VirtualKey = 0x05;
    pub const MOUSE_SIDE_FORWARD: VirtualKey = 0x06;

    pub const BACKSPACE: VirtualKey = 0x08;
    pub const TAB: VirtualKey = 0x09;
    pub const RETURN: VirtualKey = 0x0D;
    pub const SHIFT: VirtualKey = 0x10;
    pub const CONTROL: VirtualKey = 0x11;
    pub const MENU: VirtualKey = 0x12;
    pub const PAUSE: VirtualKey = 0x13;
    pub const CAPS_LOCK: VirtualKey = 0x14;
    pub const ESCAPE: VirtualKey = 0x1B;
    pub const SPACE: VirtualKey = 0x20;
    pub const PAGE_UP: VirtualKey = 0x21;
    pub const PAGE_DOWN: VirtualKey = 0x22;
    pub const END: VirtualKey = 0x23;
    pub const HOME: VirtualKey = 0x24;
    pub const LEFT_ARROW: VirtualKey = 0x25;
    pub const UP_ARROW: VirtualKey = 0x26;
    pub const RIGHT_ARROW: VirtualKey = 0x27;
    pub const DOWN_ARROW: VirtualKey = 0x28;
    pub const PRINT_SCREEN: VirtualKey = 0x2C;
    pub const INSERT: VirtualKey = 0x2D;
    pub const DELETE: VirtualKey = 0x2E;
    pub const HELP: VirtualKey = 0x2F;

    pub const LEFT_WIN: VirtualKey = 0x5B;
    pub const RIGHT_WIN: VirtualKey = 0x5C;
    pub const CONTEXT_MENU: VirtualKey = 0x5D;

    pub const V: VirtualKey = 0x56;

    pub const SCROLL_LOCK: VirtualKey = 0x91;

    pub const LEFT_SHIFT: VirtualKey = 0xA0;
    pub const RIGHT_SHIFT: VirtualKey = 0xA1;
    pub const LEFT_CONTROL: VirtualKey = 0xA2;
    pub const RIGHT_CONTROL: VirtualKey = 0xA3;
    pub const LEFT_ALT: VirtualKey = 0xA4;
    pub const RIGHT_ALT: VirtualKey = 0xA5;

    pub const OEM_1: VirtualKey = 0xBA;
    pub const OEM_PLUS: VirtualKey = 0xBB;
    pub const OEM_COMMA: VirtualKey = 0xBC;
    pub const OEM_MINUS: VirtualKey = 0xBD;
    pub const OEM_PERIOD: VirtualKey = 0xBE;
    pub const OEM_2: VirtualKey = 0xBF;
    pub const OEM_3: VirtualKey = 0xC0;
    pub const OEM_4: VirtualKey = 0xDB;
    pub const OEM_5: VirtualKey = 0xDC;
    pub const OEM_6: VirtualKey = 0xDD;
    pub const OEM_7: VirtualKey = 0xDE;

    /// Reserved unassigned virtual-key code used for menu-masking and hook liveness probes.
    pub const UNASSIGNED_MASK: VirtualKey = 0xFF;
}

pub mod scan {
    /// Hardware Set 1 scan code for the right Shift key.
    pub const RIGHT_SHIFT: u32 = 0x36;
    /// Simulated Left Control scan code (`SCANCODE_CTRL | SCANCODE_SIMULATED`) emitted by Windows
    /// keyboard drivers ahead of `VK_RMENU` for AltGr on European layouts.
    pub const ALTGR_FAKE_LEFT_CONTROL: u32 = 0x021D;
}

const CHARACTER_KEYS: &[(char, VirtualKey)] = &[
    ('0', 0x30),
    ('1', 0x31),
    ('2', 0x32),
    ('3', 0x33),
    ('4', 0x34),
    ('5', 0x35),
    ('6', 0x36),
    ('7', 0x37),
    ('8', 0x38),
    ('9', 0x39),
    ('a', 0x41),
    ('b', 0x42),
    ('c', 0x43),
    ('d', 0x44),
    ('e', 0x45),
    ('f', 0x46),
    ('g', 0x47),
    ('h', 0x48),
    ('i', 0x49),
    ('j', 0x4A),
    ('k', 0x4B),
    ('l', 0x4C),
    ('m', 0x4D),
    ('n', 0x4E),
    ('o', 0x4F),
    ('p', 0x50),
    ('q', 0x51),
    ('r', 0x52),
    ('s', 0x53),
    ('t', 0x54),
    ('u', 0x55),
    ('v', 0x56),
    ('w', 0x57),
    ('x', 0x58),
    ('y', 0x59),
    ('z', 0x5A),
    (';', vk::OEM_1),
    ('=', vk::OEM_PLUS),
    (',', vk::OEM_COMMA),
    ('-', vk::OEM_MINUS),
    ('.', vk::OEM_PERIOD),
    ('/', vk::OEM_2),
    ('`', vk::OEM_3),
    ('[', vk::OEM_4),
    ('\\', vk::OEM_5),
    (']', vk::OEM_6),
    ('\'', vk::OEM_7),
];

pub(crate) fn character_key(ch: char) -> Option<VirtualKey> {
    CHARACTER_KEYS
        .iter()
        .find(|(mapped, _)| *mapped == ch)
        .map(|(_, key)| *key)
}

pub(crate) fn character_of_key(key: VirtualKey) -> Option<char> {
    CHARACTER_KEYS
        .iter()
        .find(|(_, mapped)| *mapped == key)
        .map(|(ch, _)| *ch)
}

/// F1 to F24, in order (`VK_F1`..=`VK_F24`).
const FUNCTION_KEYS: [VirtualKey; 24] = [
    0x70, 0x71, 0x72, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7A, 0x7B, 0x7C, 0x7D, 0x7E, 0x7F,
    0x80, 0x81, 0x82, 0x83, 0x84, 0x85, 0x86, 0x87,
];

pub(crate) fn function_key(number: u8) -> Option<VirtualKey> {
    FUNCTION_KEYS
        .get(usize::from(number).checked_sub(1)?)
        .copied()
}

pub(crate) fn function_key_number(key: VirtualKey) -> Option<u8> {
    FUNCTION_KEYS
        .iter()
        .position(|&code| code == key)
        .and_then(|index| u8::try_from(index + 1).ok())
}
