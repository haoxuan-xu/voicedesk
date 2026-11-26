//! Decides from keyboard and mouse events when a shortcut goes down, comes up or is
//! interrupted, and which events to keep from the application.

use std::collections::BTreeSet;

use dictation_types::{
    AppError, AppResult, HotkeyBinding, HotkeyTriggerMode, ModifierKey, ShortcutEvent, ShortcutId,
    ShortcutState,
};

use crate::clock::now_ms;
use crate::input::{Disposition, InputEvent, InputKind};
use crate::keys::{VirtualKey, flags, modifier_of_key, vk};
pub use crate::keys_down::KeyState;
use crate::keys_down::KeysDown;
use crate::trigger::{Active, Trigger};

#[derive(Default)]
pub struct ShortcutMatcher {
    bindings: Vec<(HotkeyBinding, Trigger)>,
    down: KeysDown,
    active: Option<Active>,
    /// Events from changing the bindings, for the caller to send.
    pending: Vec<ShortcutEvent>,
}

impl ShortcutMatcher {
    pub fn new() -> Self {
        Self::default()
    }

    /// A matcher that asks `key_state` whether keys it believes are down really are, before
    /// one of them keeps a shortcut from going down. Without it, a key whose release was never
    /// seen blocks lone modifiers, Caps Lock and mouse buttons until that key is pressed again.
    pub fn with_key_state(key_state: Box<dyn KeyState>) -> Self {
        Self {
            down: KeysDown::with_key_state(key_state),
            ..Self::default()
        }
    }

    /// Events caused by changing the bindings since the last call: a shortcut removed or
    /// changed while it was down is interrupted.
    pub fn take_pending(&mut self) -> Vec<ShortcutEvent> {
        std::mem::take(&mut self.pending)
    }

    /// Replaces one with the same ID. Refuses a binding the system cannot
    /// watch, or one on the same keys as another (a key reached through Fn is the same with or
    /// without Fn). Replacing it with one on the same keys keeps a press going.
    pub fn register(&mut self, binding: HotkeyBinding) -> AppResult<()> {
        let trigger = Trigger::of(&binding)?;
        if let Some((other, _)) = self
            .bindings
            .iter()
            .find(|(other, existing)| other.id != binding.id && existing.same_keys(&trigger))
        {
            return Err(AppError::already_exists(format!(
                "shortcut '{}' already uses these keys",
                other.id
            )));
        }
        if let Some(slot) = self
            .bindings
            .iter_mut()
            .find(|(existing, existing_trigger)| {
                existing.id == binding.id && *existing_trigger == trigger
            })
        {
            slot.0 = binding;
            return Ok(());
        }
        self.unregister(&binding.id);
        self.bindings.push((binding, trigger));
        Ok(())
    }

    /// A press of it in progress is
    /// interrupted; see [`Self::take_pending`].
    pub fn unregister(&mut self, id: &ShortcutId) -> bool {
        let before = self.bindings.len();
        self.bindings.retain(|(binding, _)| &binding.id != id);
        if self.active.as_ref().is_some_and(|active| active.id() == id) {
            self.interrupt_pending();
        }
        self.bindings.len() != before
    }

    /// Interrupts a press in progress.
    pub fn clear(&mut self) {
        self.bindings.clear();
        self.interrupt_pending();
    }

    fn interrupt_pending(&mut self) {
        let mut events = Vec::new();
        self.interrupt_active(now_ms(), &mut events);
        self.pending.extend(events);
    }

    pub fn bindings(&self) -> Vec<HotkeyBinding> {
        self.bindings
            .iter()
            .map(|(binding, _)| binding.clone())
            .collect()
    }

    /// Ends a press in progress after events may have been missed and forgets what is down, so the
    /// first press after the gap is seen. Keys kept from the application stay kept until released.
    pub fn interrupt(&mut self, timestamp_ms: u64) -> Option<ShortcutEvent> {
        self.down.forget();
        let active = self.active.take()?;
        if active.deferred_press_ms().is_some() {
            return None;
        }
        Some(event(active.id(), ShortcutState::Interrupted, timestamp_ms))
    }

    /// Ends a press in progress as released when the system disables the event tap and forgets
    /// what is down, so hold-to-talk finishes normally instead of cancelling while swallowed keys
    /// stay kept until released. A deferred press that never emitted `Pressed` is dropped instead.
    pub fn release_on_disable(&mut self, timestamp_ms: u64) -> Option<ShortcutEvent> {
        self.down.forget();
        let active = self.active.take()?;
        if active.deferred_press_ms().is_some() {
            return None;
        }
        Some(event(active.id(), ShortcutState::Released, timestamp_ms))
    }

    pub fn handle(&mut self, input: InputEvent) -> (Vec<ShortcutEvent>, Disposition) {
        let mut events = Vec::new();
        let disposition = match input.kind {
            InputKind::KeyDown { key, repeat } => self.key_down(key, repeat, input, &mut events),
            InputKind::KeyUp { key } => self.key_up(key, input, &mut events),
            InputKind::FlagsChanged { key } if key == vk::CAPS_LOCK => {
                self.caps_lock(input, &mut events);
                Disposition::PassThrough
            }
            InputKind::FlagsChanged { key } => {
                self.modifier_changed(key, input, &mut events);
                self.disposition_of_modifier(key)
            }
            InputKind::MouseDown { button } => self.mouse_down(button, input, &mut events),
            InputKind::MouseUp { button } => self.mouse_up(button, input, &mut events),
            InputKind::MouseDragged { button } if self.down.swallowed_buttons.contains(&button) => {
                Disposition::Swallow
            }
            InputKind::MouseDragged { button } => {
                self.down.buttons.insert(button);
                self.interrupt_modifier_trigger(input.timestamp_ms, &mut events);
                Disposition::PassThrough
            }
            InputKind::Scroll => {
                self.interrupt_modifier_trigger(input.timestamp_ms, &mut events);
                Disposition::PassThrough
            }
        };
        if !matches!(input.kind, InputKind::FlagsChanged { key } if key == vk::CAPS_LOCK) {
            self.down.caps_lock_on = Some(input.flags & flags::CAPS_LOCK != 0);
        }
        (events, disposition)
    }

    fn key_down(
        &mut self,
        key: VirtualKey,
        repeat: bool,
        input: InputEvent,
        events: &mut Vec<ShortcutEvent>,
    ) -> Disposition {
        if self.down.swallowed_keys.contains(&key) {
            if repeat {
                return Disposition::Swallow;
            }
            self.down.swallowed_keys.remove(&key);
        }
        if repeat {
            return Disposition::PassThrough;
        }
        self.down.sync_held(input);
        self.interrupt_active(input.timestamp_ms, events);
        let found = self
            .bindings
            .iter()
            .find_map(|(binding, trigger)| match trigger {
                Trigger::Combination {
                    key: wanted,
                    modifiers,
                } if *wanted == key && self.down.holding_exactly(key, modifiers) => {
                    Some((binding.id.clone(), modifiers.clone()))
                }
                _ => None,
            });
        match found {
            Some((id, modifiers)) => {
                events.push(event(&id, ShortcutState::Pressed, input.timestamp_ms));
                self.active = Some(Active::Combination { id, key, modifiers });
                self.down.swallowed_keys.insert(key);
                Disposition::Swallow
            }
            None => {
                self.down.others.insert(key);
                Disposition::PassThrough
            }
        }
    }

    fn key_up(
        &mut self,
        key: VirtualKey,
        input: InputEvent,
        events: &mut Vec<ShortcutEvent>,
    ) -> Disposition {
        self.down.others.remove(&key);
        if !self.down.swallowed_keys.remove(&key) {
            return Disposition::PassThrough;
        }
        if matches!(&self.active, Some(Active::Combination { key: down, .. }) if *down == key) {
            self.release_active(input.timestamp_ms, events);
        }
        Disposition::Swallow
    }

    fn caps_lock(&mut self, input: InputEvent, events: &mut Vec<ShortcutEvent>) {
        let on = input.flags & flags::CAPS_LOCK != 0;
        let pressed = self.down.caps_lock_on != Some(on);
        self.down.caps_lock_on = Some(on);
        if !pressed {
            return;
        }
        self.down.sync_held(input);
        self.interrupt_active(input.timestamp_ms, events);
        if !self.down.held.is_empty() || !self.down.nothing_else_down() {
            return;
        }
        if let Some(id) = self.bound(|trigger| *trigger == Trigger::CapsLock) {
            events.push(event(&id, ShortcutState::Pressed, input.timestamp_ms));
            events.push(event(&id, ShortcutState::Released, input.timestamp_ms));
        }
    }

    /// Fn kept as a shortcut on its own is kept from other applications, so one that also
    /// watches it does not start as well. Only standalone Fn: its state matters to no application,
    /// as the keyboard and the system turn Fn with another key into a key of its own before then,
    /// while the system reads the state of the other modifiers from these very events, and keeping
    /// them would change what is typed while one is held.
    fn disposition_of_modifier(&self, key: VirtualKey) -> Disposition {
        let kept = modifier_of_key(key) == Some(ModifierKey::Fn)
            && self
                .bound(|trigger| {
                    matches!(
                        trigger,
                        Trigger::Modifiers(modifiers)
                            if modifiers.len() == 1 && modifiers.contains(&ModifierKey::Fn)
                    )
                })
                .is_some();
        if kept {
            Disposition::Swallow
        } else {
            Disposition::PassThrough
        }
    }

    fn modifier_changed(
        &mut self,
        key: VirtualKey,
        input: InputEvent,
        events: &mut Vec<ShortcutEvent>,
    ) {
        let before = self.down.held.clone();
        self.down.sync_held(input);
        let went_down = self.down.held.difference(&before).next().is_some();
        let still_held = match &self.active {
            None => None,
            Some(Active::Combination { modifiers, .. }) => {
                Some(modifiers.is_subset(&self.down.held))
            }
            Some(Active::Modifiers { modifiers, .. }) => Some(modifiers.is_subset(&self.down.held)),
            Some(Active::MouseButton { .. }) => Some(true),
        };
        match still_held {
            Some(false) => self.release_active(input.timestamp_ms, events),
            Some(true) if went_down => self.interrupt_active(input.timestamp_ms, events),
            Some(true) | None => {}
        }
        if self.active.is_some() {
            return;
        }
        let Some(modifier) = modifier_of_key(key) else {
            return;
        };
        if !went_down || !self.down.held.contains(&modifier) || !self.down.nothing_else_down() {
            return;
        }
        if let Some((id, modifiers, defer)) = self.matching_modifiers() {
            let deferred_press_ms = if defer {
                Some(input.timestamp_ms)
            } else {
                events.push(event(&id, ShortcutState::Pressed, input.timestamp_ms));
                None
            };
            self.active = Some(Active::Modifiers {
                id,
                modifiers,
                deferred_press_ms,
            });
        }
    }

    fn matching_modifiers(&self) -> Option<(ShortcutId, BTreeSet<ModifierKey>, bool)> {
        self.bindings
            .iter()
            .find_map(|(binding, trigger)| match trigger {
                Trigger::Modifiers(modifiers) if *modifiers == self.down.held => {
                    let defer = binding.trigger_mode != HotkeyTriggerMode::HoldToTalk;
                    Some((binding.id.clone(), modifiers.clone(), defer))
                }
                _ => None,
            })
    }

    fn mouse_down(
        &mut self,
        button: i64,
        input: InputEvent,
        events: &mut Vec<ShortcutEvent>,
    ) -> Disposition {
        self.down.sync_held(input);
        self.down.swallowed_buttons.remove(&button);
        self.down.buttons.remove(&button);
        let Some(id) = self.bound(|trigger| *trigger == Trigger::MouseButton(button)) else {
            self.interrupt_modifier_trigger(input.timestamp_ms, events);
            self.down.buttons.insert(button);
            return Disposition::PassThrough;
        };
        self.interrupt_active(input.timestamp_ms, events);
        if !self.down.held.is_empty() || !self.down.nothing_else_down() {
            self.down.buttons.insert(button);
            return Disposition::PassThrough;
        }
        events.push(event(&id, ShortcutState::Pressed, input.timestamp_ms));
        self.active = Some(Active::MouseButton { id, button });
        self.down.swallowed_buttons.insert(button);
        Disposition::Swallow
    }

    fn mouse_up(
        &mut self,
        button: i64,
        input: InputEvent,
        events: &mut Vec<ShortcutEvent>,
    ) -> Disposition {
        if !self.down.swallowed_buttons.remove(&button) {
            self.down.buttons.remove(&button);
            return Disposition::PassThrough;
        }
        if matches!(&self.active, Some(Active::MouseButton { button: down, .. }) if *down == button)
        {
            self.release_active(input.timestamp_ms, events);
        }
        Disposition::Swallow
    }

    fn bound(&self, wanted: impl Fn(&Trigger) -> bool) -> Option<ShortcutId> {
        self.bindings
            .iter()
            .find(|(_, trigger)| wanted(trigger))
            .map(|(binding, _)| binding.id.clone())
    }

    fn release_active(&mut self, timestamp_ms: u64, events: &mut Vec<ShortcutEvent>) {
        if let Some(active) = self.active.take() {
            if let Some(pressed_at) = active.deferred_press_ms() {
                events.push(event(active.id(), ShortcutState::Pressed, pressed_at));
            }
            events.push(event(active.id(), ShortcutState::Released, timestamp_ms));
        }
    }

    /// Interrupts a modifier-only shortcut when a click, drag or scroll uses the held modifiers
    /// for something else, as in Shift-click or Control-scroll. Combinations with a main key and
    /// mouse side buttons stay down.
    fn interrupt_modifier_trigger(&mut self, timestamp_ms: u64, events: &mut Vec<ShortcutEvent>) {
        if matches!(self.active, Some(Active::Modifiers { .. })) {
            self.interrupt_active(timestamp_ms, events);
        }
    }

    fn interrupt_active(&mut self, timestamp_ms: u64, events: &mut Vec<ShortcutEvent>) {
        if let Some(active) = self.active.take()
            && active.deferred_press_ms().is_none()
        {
            events.push(event(active.id(), ShortcutState::Interrupted, timestamp_ms));
        }
    }
}

fn event(id: &ShortcutId, state: ShortcutState, timestamp_ms: u64) -> ShortcutEvent {
    ShortcutEvent {
        binding_id: id.clone(),
        state,
        timestamp_ms,
    }
}
