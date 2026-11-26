//! Standard X11/XKB KeySym numeric constants and Unicode scalar conversions fixed by the
//! X11 KeySym specification: a reference table, not configuration.

use dictation_types::PasteShortcut;

pub const NO_SYMBOL: u32 = 0;
pub const BACKSPACE: u32 = 0xFF08;
pub const TAB: u32 = 0xFF09;
pub const LINEFEED: u32 = 0xFF0A;
pub const RETURN: u32 = 0xFF0D;
pub const ESCAPE: u32 = 0xFF1B;
pub const SCROLL_LOCK: u32 = 0xFF14;
pub const INSERT: u32 = 0xFF63;
pub const NUM_LOCK: u32 = 0xFF7F;
pub const SHIFT_L: u32 = 0xFFE1;
pub const CONTROL_L: u32 = 0xFFE3;
pub const V_UPPER: u32 = 0x0056;
pub const V_LOWER: u32 = 0x0076;
/// Base prefix for direct Unicode keysyms (`0x0100_0000 | code_point` for U+0100..=U+10FFFF).
pub const UNICODE_BASE: u32 = 0x0100_0000;
pub const UNICODE_DIRECT_MIN: u32 = 0x0100;
pub const UNICODE_MAX: u32 = 0x10_FFFF;
pub const ASCII_PRINTABLE_MIN: u32 = 0x0020;
pub const ASCII_PRINTABLE_MAX: u32 = 0x007E;
pub const LATIN1_MIN: u32 = 0x00A0;
pub const LATIN1_MAX: u32 = 0x00FF;
pub const LATIN_UPPER_A: u32 = 0x0041;
pub const LATIN_UPPER_Z: u32 = 0x005A;
pub const LATIN_LOWER_A: u32 = 0x0061;
pub const LATIN_LOWER_Z: u32 = 0x007A;
pub const LATIN_CASE_OFFSET: u32 = 0x0020;
pub const LATIN1_UPPER_AGRAVE: u32 = 0x00C0;
pub const LATIN1_UPPER_ODIAERESIS: u32 = 0x00D6;
pub const LATIN1_UPPER_OSLASH: u32 = 0x00D8;
pub const LATIN1_UPPER_THORN: u32 = 0x00DE;
pub const LATIN1_LOWER_AGRAVE: u32 = 0x00E0;
pub const LATIN1_LOWER_ODIAERESIS: u32 = 0x00F6;
pub const LATIN1_LOWER_OSLASH: u32 = 0x00F8;
pub const LATIN1_LOWER_THORN: u32 = 0x00FE;

/// Keysym chord sent through a keysym-based keyboard backend for a [`PasteShortcut`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PasteKeysymChord {
    /// Modifier keysyms pressed in order before tapping `key` and released in reverse order after.
    pub modifiers: &'static [u32],
    /// Main keysym tapped while `modifiers` are held.
    pub key: u32,
}

/// Maps `shortcut` to the XKB keysyms sent via `RemoteDesktop.NotifyKeyboardKeysym`.
pub const fn paste_keysym_chord(shortcut: PasteShortcut) -> PasteKeysymChord {
    match shortcut {
        PasteShortcut::Standard => PasteKeysymChord {
            modifiers: &[CONTROL_L],
            key: V_LOWER,
        },
        PasteShortcut::CtrlShiftV => PasteKeysymChord {
            modifiers: &[CONTROL_L, SHIFT_L],
            key: V_LOWER,
        },
        PasteShortcut::ShiftInsert => PasteKeysymChord {
            modifiers: &[SHIFT_L],
            key: INSERT,
        },
    }
}

/// Converts a UTF-8 string into the sequence of X11/XKB keysyms to type.
///
/// Newlines (`\n`, `\r\n`, `\r`) map to `XK_Linefeed` (`0xFF0A`) rather than `XK_Return`
/// (`0xFF0D`) so multiline text is sent as character input without submitting chat boxes.
pub fn text_to_keysyms(text: &str) -> Vec<u32> {
    let mut out = Vec::with_capacity(text.chars().count());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            out.push(LINEFEED);
            continue;
        }
        if let Some(sym) = char_to_keysym(ch) {
            out.push(sym);
        }
    }
    out
}

/// Converts one Unicode scalar value to its X11/XKB KeySym per the X11 KeySym specification.
pub fn char_to_keysym(ch: char) -> Option<u32> {
    match ch {
        '\t' => Some(TAB),
        '\n' | '\r' => Some(LINEFEED),
        '\u{0008}' => Some(BACKSPACE),
        _ => {
            let cp = u32::from(ch);
            if (ASCII_PRINTABLE_MIN..=ASCII_PRINTABLE_MAX).contains(&cp)
                || (LATIN1_MIN..=LATIN1_MAX).contains(&cp)
            {
                Some(cp)
            } else if (UNICODE_DIRECT_MIN..=UNICODE_MAX).contains(&cp) {
                Some(UNICODE_BASE | cp)
            } else {
                None
            }
        }
    }
}
