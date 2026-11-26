//! Converts raw Windows low-level hook events into normalized key capture events while
//! recording a shortcut. Main keys are swallowed, Win/Alt releases are masked so they do not
//! activate the Start menu or window menu bar, and mouse buttons pass through ignored.

use std::collections::BTreeSet;

use dictation_types::{CapturedKey, KeyCaptureEvent, ModifierKey};

use crate::input::{HookAction, InputEvent, InputKind};
use crate::keys::{VirtualKey, is_menu_modifier, key_code_of, modifier_of_key, vk};

#[derive(Default)]
pub(crate) struct KeyCaptureState {
    held: BTreeSet<ModifierKey>,
    swallowed_keys: BTreeSet<VirtualKey>,
    last_key_down: Option<VirtualKey>,
}

impl KeyCaptureState {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn handle(&mut self, input: InputEvent) -> (Vec<KeyCaptureEvent>, HookAction) {
        match input.kind {
            InputKind::KeyDown { key } if key == vk::CAPS_LOCK => {
                self.modifier_down(key, ModifierKey::CapsLock)
            }
            InputKind::KeyUp { key } if key == vk::CAPS_LOCK => {
                self.modifier_up(key, ModifierKey::CapsLock)
            }
            InputKind::KeyDown { key } => match modifier_of_key(key) {
                Some(modifier) => self.modifier_down(key, modifier),
                None => self.key_down(key),
            },
            InputKind::KeyUp { key } => match modifier_of_key(key) {
                Some(modifier) => self.modifier_up(key, modifier),
                None => self.key_up(key),
            },
            InputKind::MouseDown { .. } | InputKind::MouseUp { .. } | InputKind::Scroll => {
                (Vec::new(), HookAction::pass_through())
            }
        }
    }

    fn modifier_down(
        &mut self,
        key: VirtualKey,
        modifier: ModifierKey,
    ) -> (Vec<KeyCaptureEvent>, HookAction) {
        if !self.held.insert(modifier) {
            return (Vec::new(), HookAction::pass_through());
        }
        self.last_key_down = Some(key);
        let event = KeyCaptureEvent {
            key: CapturedKey::Modifier(modifier),
            pressed: true,
            held_modifiers: self.held_modifiers(),
            repeat: false,
        };
        (vec![event], HookAction::pass_through())
    }

    fn modifier_up(
        &mut self,
        key: VirtualKey,
        modifier: ModifierKey,
    ) -> (Vec<KeyCaptureEvent>, HookAction) {
        self.held.remove(&modifier);
        if self.last_key_down == Some(key) {
            self.last_key_down = None;
        }
        let event = KeyCaptureEvent {
            key: CapturedKey::Modifier(modifier),
            pressed: false,
            held_modifiers: self.held_modifiers(),
            repeat: false,
        };
        let action = if is_menu_modifier(modifier) {
            HookAction::pass_through_with_menu_mask()
        } else {
            HookAction::pass_through()
        };
        (vec![event], action)
    }

    fn key_down(&mut self, key: VirtualKey) -> (Vec<KeyCaptureEvent>, HookAction) {
        let Some(key_code) = key_code_of(key) else {
            return (Vec::new(), HookAction::pass_through());
        };
        if self.swallowed_keys.contains(&key) {
            if self.last_key_down == Some(key) {
                return (Vec::new(), HookAction::swallow());
            }
            self.swallowed_keys.remove(&key);
        }
        self.last_key_down = Some(key);
        self.swallowed_keys.insert(key);
        let event = KeyCaptureEvent {
            key: CapturedKey::Key(key_code),
            pressed: true,
            held_modifiers: self.held_modifiers(),
            repeat: false,
        };
        let action = if self.held.iter().any(|modifier| is_menu_modifier(*modifier)) {
            HookAction::swallow_with_menu_mask()
        } else {
            HookAction::swallow()
        };
        (vec![event], action)
    }

    fn key_up(&mut self, key: VirtualKey) -> (Vec<KeyCaptureEvent>, HookAction) {
        if self.last_key_down == Some(key) {
            self.last_key_down = None;
        }
        let action = if self.swallowed_keys.remove(&key) {
            HookAction::swallow()
        } else {
            HookAction::pass_through()
        };
        let events = key_code_of(key)
            .map(|key_code| KeyCaptureEvent {
                key: CapturedKey::Key(key_code),
                pressed: false,
                held_modifiers: self.held_modifiers(),
                repeat: false,
            })
            .into_iter()
            .collect();
        (events, action)
    }

    fn held_modifiers(&self) -> Vec<ModifierKey> {
        self.held.iter().copied().collect()
    }
}
