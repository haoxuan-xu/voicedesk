//! Converts raw macOS keyboard events into normalized key capture events while recording a
//! shortcut. Mouse clicks and side buttons pass through without emitting capture events.

use std::collections::BTreeSet;

use dictation_types::{CapturedKey, KeyCaptureEvent, ModifierKey};

use crate::input::{Disposition, InputEvent, InputKind};
use crate::keys::{flags, key_code_of, modifier_of_key, vk};
use crate::keys_down::KeysDown;

#[derive(Default)]
pub(crate) struct KeyCaptureState {
    down: KeysDown,
}

impl KeyCaptureState {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn reset(&mut self) {
        self.down.forget();
    }

    pub(crate) fn handle(&mut self, input: InputEvent) -> (Vec<KeyCaptureEvent>, Disposition) {
        let mut events = Vec::new();
        let disposition = match input.kind {
            InputKind::FlagsChanged { key } if key == vk::CAPS_LOCK => {
                self.caps_lock(input, &mut events);
                Disposition::PassThrough
            }
            InputKind::FlagsChanged { key } => {
                self.modifier_changed(key, input, &mut events);
                if modifier_of_key(key) == Some(ModifierKey::Fn) {
                    Disposition::Swallow
                } else {
                    Disposition::PassThrough
                }
            }
            InputKind::KeyDown { key, repeat } => self.key_down(key, repeat, input, &mut events),
            InputKind::KeyUp { key } => self.key_up(key, input, &mut events),
            InputKind::MouseDown { .. }
            | InputKind::MouseUp { .. }
            | InputKind::MouseDragged { .. }
            | InputKind::Scroll => Disposition::PassThrough,
        };
        if !matches!(input.kind, InputKind::FlagsChanged { key } if key == vk::CAPS_LOCK) {
            self.down.caps_lock_on = Some(input.flags & flags::CAPS_LOCK != 0);
        }
        (events, disposition)
    }

    fn caps_lock(&mut self, input: InputEvent, events: &mut Vec<KeyCaptureEvent>) {
        let on = input.flags & flags::CAPS_LOCK != 0;
        let pressed = self.down.caps_lock_on != Some(on);
        self.down.caps_lock_on = Some(on);
        if !pressed {
            return;
        }
        self.down.sync_held(input);
        let mut with_caps: BTreeSet<ModifierKey> = self.down.held.clone();
        with_caps.insert(ModifierKey::CapsLock);
        events.push(KeyCaptureEvent {
            key: CapturedKey::Modifier(ModifierKey::CapsLock),
            pressed: true,
            held_modifiers: with_caps.into_iter().collect(),
            repeat: false,
        });
        events.push(KeyCaptureEvent {
            key: CapturedKey::Modifier(ModifierKey::CapsLock),
            pressed: false,
            held_modifiers: self.held_modifiers(),
            repeat: false,
        });
    }

    fn modifier_changed(&mut self, key: u16, input: InputEvent, events: &mut Vec<KeyCaptureEvent>) {
        let before = self.down.held.clone();
        self.down.sync_held(input);
        let after = self.down.held.clone();
        let held_modifiers: Vec<ModifierKey> = after.iter().copied().collect();

        if let Some(modifier) = modifier_of_key(key) {
            let was_down = before.contains(&modifier);
            let is_down = after.contains(&modifier);
            if was_down != is_down {
                events.push(KeyCaptureEvent {
                    key: CapturedKey::Modifier(modifier),
                    pressed: is_down,
                    held_modifiers,
                    repeat: false,
                });
                return;
            }
        }
        for &modifier in before.difference(&after) {
            events.push(KeyCaptureEvent {
                key: CapturedKey::Modifier(modifier),
                pressed: false,
                held_modifiers: held_modifiers.clone(),
                repeat: false,
            });
        }
        for &modifier in after.difference(&before) {
            events.push(KeyCaptureEvent {
                key: CapturedKey::Modifier(modifier),
                pressed: true,
                held_modifiers: held_modifiers.clone(),
                repeat: false,
            });
        }
    }

    fn key_down(
        &mut self,
        key: u16,
        repeat: bool,
        input: InputEvent,
        events: &mut Vec<KeyCaptureEvent>,
    ) -> Disposition {
        self.down.sync_held(input);
        let Some(key_code) = key_code_of(key) else {
            return Disposition::PassThrough;
        };
        self.down.swallowed_keys.insert(key);
        if repeat {
            return Disposition::Swallow;
        }
        events.push(KeyCaptureEvent {
            key: CapturedKey::Key(key_code),
            pressed: true,
            held_modifiers: self.held_modifiers(),
            repeat: false,
        });
        Disposition::Swallow
    }

    fn key_up(
        &mut self,
        key: u16,
        input: InputEvent,
        events: &mut Vec<KeyCaptureEvent>,
    ) -> Disposition {
        self.down.sync_held(input);
        let disposition = if self.down.swallowed_keys.remove(&key) {
            Disposition::Swallow
        } else {
            Disposition::PassThrough
        };
        if let Some(key_code) = key_code_of(key) {
            events.push(KeyCaptureEvent {
                key: CapturedKey::Key(key_code),
                pressed: false,
                held_modifiers: self.held_modifiers(),
                repeat: false,
            });
        }
        disposition
    }

    fn held_modifiers(&self) -> Vec<ModifierKey> {
        self.down.held.iter().copied().collect()
    }
}
