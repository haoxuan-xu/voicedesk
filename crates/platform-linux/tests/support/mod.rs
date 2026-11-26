#![allow(dead_code)]

use dictation_types::{
    HotkeyBinding, HotkeyTriggerMode, KeyCode, ModifierKey, ShortcutEvent, ShortcutId,
    ShortcutState,
};
use platform_linux::x11::keys::{X11Button, X11Keycode};
use platform_linux::x11::{Disposition, InputEvent, InputKind, ShortcutMatcher};

pub const KEY_A: X11Keycode = 38;
pub const KEY_E: X11Keycode = 26;
pub const SPACE: X11Keycode = 65;

pub fn id(name: &str) -> ShortcutId {
    ShortcutId::new(name)
}

pub fn lone(name: &str, modifier: ModifierKey) -> HotkeyBinding {
    HotkeyBinding::standalone_modifier(id(name), modifier, HotkeyTriggerMode::HoldToTalk)
}

pub fn lone_toggle(name: &str, modifier: ModifierKey) -> HotkeyBinding {
    HotkeyBinding::standalone_modifier(id(name), modifier, HotkeyTriggerMode::ToggleOnPress)
}

pub fn lone_double_tap(name: &str, modifier: ModifierKey) -> HotkeyBinding {
    HotkeyBinding::standalone_modifier(id(name), modifier, HotkeyTriggerMode::DoubleTapToggle)
}

pub fn chord(name: &str, modifiers: &[ModifierKey]) -> HotkeyBinding {
    HotkeyBinding::modifier_combination(id(name), modifiers.to_vec(), HotkeyTriggerMode::HoldToTalk)
}

pub fn chord_toggle(name: &str, modifiers: &[ModifierKey]) -> HotkeyBinding {
    HotkeyBinding::modifier_combination(
        id(name),
        modifiers.to_vec(),
        HotkeyTriggerMode::ToggleOnPress,
    )
}

pub fn combo(name: &str, modifiers: &[ModifierKey], key: KeyCode) -> HotkeyBinding {
    HotkeyBinding::combination(
        id(name),
        modifiers.to_vec(),
        key,
        HotkeyTriggerMode::HoldToTalk,
    )
}

pub fn states(events: &[ShortcutEvent]) -> Vec<(String, ShortcutState)> {
    events
        .iter()
        .map(|ev| (ev.binding_id.as_str().to_owned(), ev.state))
        .collect()
}

pub fn one(name: &str, state: ShortcutState) -> Vec<(String, ShortcutState)> {
    vec![(name.to_owned(), state)]
}

/// Feeds normalized X11 raw events into a matcher with a steadily advancing clock.
pub struct Keys {
    pub matcher: ShortcutMatcher,
    pub now: u64,
}

impl Keys {
    pub fn with(bindings: Vec<HotkeyBinding>) -> Self {
        let mut matcher = ShortcutMatcher::new();
        for binding in bindings {
            matcher.register(binding).unwrap();
        }
        Self {
            matcher,
            now: 1_000,
        }
    }

    pub fn send(&mut self, kind: InputKind) -> (Vec<ShortcutEvent>, Disposition) {
        self.now += 10;
        self.matcher.handle(InputEvent::new(kind, self.now))
    }

    pub fn down(&mut self, keycode: X11Keycode) -> (Vec<ShortcutEvent>, Disposition) {
        self.send(InputKind::KeyDown {
            keycode,
            repeat: false,
        })
    }

    pub fn repeat(&mut self, keycode: X11Keycode) -> (Vec<ShortcutEvent>, Disposition) {
        self.send(InputKind::KeyDown {
            keycode,
            repeat: true,
        })
    }

    pub fn up(&mut self, keycode: X11Keycode) -> (Vec<ShortcutEvent>, Disposition) {
        self.send(InputKind::KeyUp { keycode })
    }

    pub fn button_down(&mut self, button: X11Button) -> (Vec<ShortcutEvent>, Disposition) {
        self.send(InputKind::ButtonDown { button })
    }

    pub fn button_up(&mut self, button: X11Button) -> (Vec<ShortcutEvent>, Disposition) {
        self.send(InputKind::ButtonUp { button })
    }

    pub fn scroll(&mut self) -> (Vec<ShortcutEvent>, Disposition) {
        self.send(InputKind::Scroll)
    }
}
