//! Converts X11 raw input events into normalized key capture events while recording a shortcut.
//! Pointer buttons (including mouse side buttons) and key auto-repeats are ignored.

use std::collections::BTreeSet;

use dictation_types::{CapturedKey, KeyCaptureEvent, ModifierKey};

use crate::x11::input::{Disposition, InputEvent, InputKind};
use crate::x11::keys::{X11Keycode, kc, key_code_of, sided_modifier_of_keycode};

#[derive(Default)]
pub(crate) struct KeyCaptureState {
    held: BTreeSet<ModifierKey>,
}

impl KeyCaptureState {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn handle(&mut self, input: InputEvent) -> (Vec<KeyCaptureEvent>, Disposition) {
        match input.kind {
            InputKind::KeyDown { keycode, repeat } => {
                if repeat {
                    return (Vec::new(), Disposition::PassThrough);
                }
                self.key_down(keycode)
            }
            InputKind::KeyUp { keycode } => self.key_up(keycode),
            InputKind::ButtonDown { .. } | InputKind::ButtonUp { .. } | InputKind::Scroll => {
                (Vec::new(), Disposition::PassThrough)
            }
        }
    }

    fn key_down(&mut self, keycode: X11Keycode) -> (Vec<KeyCaptureEvent>, Disposition) {
        if let Some(modifier) = modifier_of_keycode(keycode) {
            if !self.held.insert(modifier) {
                return (Vec::new(), Disposition::PassThrough);
            }
            return (
                vec![KeyCaptureEvent {
                    key: CapturedKey::Modifier(modifier),
                    pressed: true,
                    held_modifiers: self.held_modifiers(),
                    repeat: false,
                }],
                Disposition::PassThrough,
            );
        }
        let events = key_code_of(keycode)
            .map(|key_code| KeyCaptureEvent {
                key: CapturedKey::Key(key_code),
                pressed: true,
                held_modifiers: self.held_modifiers(),
                repeat: false,
            })
            .into_iter()
            .collect();
        (events, Disposition::PassThrough)
    }

    fn key_up(&mut self, keycode: X11Keycode) -> (Vec<KeyCaptureEvent>, Disposition) {
        if let Some(modifier) = modifier_of_keycode(keycode) {
            self.held.remove(&modifier);
            return (
                vec![KeyCaptureEvent {
                    key: CapturedKey::Modifier(modifier),
                    pressed: false,
                    held_modifiers: self.held_modifiers(),
                    repeat: false,
                }],
                Disposition::PassThrough,
            );
        }
        let events = key_code_of(keycode)
            .map(|key_code| KeyCaptureEvent {
                key: CapturedKey::Key(key_code),
                pressed: false,
                held_modifiers: self.held_modifiers(),
                repeat: false,
            })
            .into_iter()
            .collect();
        (events, Disposition::PassThrough)
    }

    fn held_modifiers(&self) -> Vec<ModifierKey> {
        self.held.iter().copied().collect()
    }
}

fn modifier_of_keycode(keycode: X11Keycode) -> Option<ModifierKey> {
    if keycode == kc::CAPS_LOCK {
        Some(ModifierKey::CapsLock)
    } else {
        sided_modifier_of_keycode(keycode)
    }
}
