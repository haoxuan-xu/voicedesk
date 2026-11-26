//! Normalized X11 raw input events, decoupled from X11 wire types so matching rules can be
//! tested without a running X server.

use crate::x11::keys::{X11Button, X11Keycode};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputKind {
    /// `repeat` is true for X11 auto-repeat key presses while a key is held.
    KeyDown {
        keycode: X11Keycode,
        repeat: bool,
    },
    KeyUp {
        keycode: X11Keycode,
    },
    /// Pointer button press (1=left, 2=middle, 3=right, 4..=7=scroll, 8=back, 9=forward).
    ButtonDown {
        button: X11Button,
    },
    ButtonUp {
        button: X11Button,
    },
    Scroll,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InputEvent {
    pub kind: InputKind,
    /// Milliseconds on this package's monotonic clock.
    pub timestamp_ms: u64,
}

impl InputEvent {
    pub fn new(kind: InputKind, timestamp_ms: u64) -> Self {
        Self { kind, timestamp_ms }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Disposition {
    PassThrough,
    Swallow,
}
