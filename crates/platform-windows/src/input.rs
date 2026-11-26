//! Platform-neutral representations of Windows keyboard and mouse hook events, so the matching
//! rules can be tested on any operating system.

use crate::keys::VirtualKey;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    SideBack,
    SideForward,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputKind {
    /// A key went down (`WM_KEYDOWN` or `WM_SYSKEYDOWN`). Includes OS auto-repeat events.
    KeyDown {
        key: VirtualKey,
    },
    /// A key came up (`WM_KEYUP` or `WM_SYSKEYUP`).
    KeyUp {
        key: VirtualKey,
    },
    MouseDown {
        button: MouseButton,
    },
    MouseUp {
        button: MouseButton,
    },
    /// Vertical or horizontal mouse wheel scroll.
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HookAction {
    pub disposition: Disposition,
    /// Inject an unassigned key mask before passing the release on, so releasing Win or Alt does
    /// not open the Start menu or focus the foreground window's menu bar.
    pub mask_menu: bool,
}

impl HookAction {
    pub const fn pass_through() -> Self {
        Self {
            disposition: Disposition::PassThrough,
            mask_menu: false,
        }
    }

    pub const fn swallow() -> Self {
        Self {
            disposition: Disposition::Swallow,
            mask_menu: false,
        }
    }

    pub const fn swallow_with_menu_mask() -> Self {
        Self {
            disposition: Disposition::Swallow,
            mask_menu: true,
        }
    }

    pub const fn pass_through_with_menu_mask() -> Self {
        Self {
            disposition: Disposition::PassThrough,
            mask_menu: true,
        }
    }
}
