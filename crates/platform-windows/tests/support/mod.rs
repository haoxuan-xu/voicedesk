#![allow(dead_code)]

use dictation_types::{
    HotkeyBinding, HotkeyTriggerMode, KeyCode, ModifierKey, ShortcutEvent, ShortcutId,
    ShortcutState,
};
use platform_windows::keys::{VirtualKey, vk};
use platform_windows::{HookAction, InputEvent, InputKind, MouseButton, ShortcutMatcher};

pub const KEY_A: VirtualKey = 0x41;
pub const KEY_E: VirtualKey = 0x45;
pub const SPACE: VirtualKey = vk::SPACE;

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

pub fn combo_toggle(name: &str, modifiers: &[ModifierKey], key: KeyCode) -> HotkeyBinding {
    HotkeyBinding::combination(
        id(name),
        modifiers.to_vec(),
        key,
        HotkeyTriggerMode::ToggleOnPress,
    )
}

pub fn states(events: &[ShortcutEvent]) -> Vec<(String, ShortcutState)> {
    events
        .iter()
        .map(|event| (event.binding_id.as_str().to_owned(), event.state))
        .collect()
}

pub fn one(name: &str, state: ShortcutState) -> Vec<(String, ShortcutState)> {
    vec![(name.to_owned(), state)]
}

/// Drives a `ShortcutMatcher` with advancing synthetic timestamps.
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
        Self { matcher, now: 1000 }
    }

    pub fn send(&mut self, kind: InputKind) -> (Vec<ShortcutEvent>, HookAction) {
        self.now += 10;
        self.matcher.handle(InputEvent::new(kind, self.now))
    }

    pub fn key_down(&mut self, key: VirtualKey) -> (Vec<ShortcutEvent>, HookAction) {
        self.send(InputKind::KeyDown { key })
    }

    pub fn key_up(&mut self, key: VirtualKey) -> (Vec<ShortcutEvent>, HookAction) {
        self.send(InputKind::KeyUp { key })
    }

    pub fn mouse_down(&mut self, button: MouseButton) -> (Vec<ShortcutEvent>, HookAction) {
        self.send(InputKind::MouseDown { button })
    }

    pub fn mouse_up(&mut self, button: MouseButton) -> (Vec<ShortcutEvent>, HookAction) {
        self.send(InputKind::MouseUp { button })
    }

    pub fn scroll(&mut self) -> (Vec<ShortcutEvent>, HookAction) {
        self.send(InputKind::Scroll)
    }
}
