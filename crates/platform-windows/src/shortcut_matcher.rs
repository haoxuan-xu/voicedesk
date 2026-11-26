//! Decides from Windows keyboard and mouse events when a shortcut goes down, comes up, or is
//! interrupted, which events to keep from applications, and when to mask menu activation.

use std::collections::BTreeSet;

use dictation_types::{
    AppError, AppResult, HotkeyBinding, HotkeyTriggerMode, ModifierKey, ShortcutEvent, ShortcutId,
    ShortcutState,
};

use crate::clock::now_ms;
use crate::input::{HookAction, InputEvent, InputKind, MouseButton};
use crate::keys::{VirtualKey, is_menu_modifier, modifier_of_key, vk};
pub use crate::keys_down::KeyState;
use crate::keys_down::KeysDown;
use crate::trigger::{Active, Trigger};

#[derive(Default)]
pub struct ShortcutMatcher {
    bindings: Vec<(HotkeyBinding, Trigger)>,
    down: KeysDown,
    active: Option<Active>,
    /// Win/Alt modifiers that participated in a swallowed combination or a released
    /// multi-modifier chord and therefore need a dummy-key mask when released so the Start menu
    /// or foreground menu bar does not activate.
    menu_mask_pending: BTreeSet<ModifierKey>,
    /// Events from changing the bindings, for the caller to send.
    pending: Vec<ShortcutEvent>,
}

impl ShortcutMatcher {
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates a matcher that queries `key_state` to drop stale passed-through state after missed
    /// releases (for example while an elevated window or secure desktop had focus).
    pub fn with_key_state(key_state: Box<dyn KeyState>) -> Self {
        Self {
            down: KeysDown::with_key_state(key_state),
            ..Self::default()
        }
    }

    /// Returns and drains events caused by changing bindings since the last call.
    pub fn take_pending(&mut self) -> Vec<ShortcutEvent> {
        std::mem::take(&mut self.pending)
    }

    /// Replaces a binding with the same ID. Refuses bindings Windows cannot watch or bindings on
    /// the same keys as another ID. Replacing with the same keys keeps a press in progress.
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

    /// Removes a binding by ID. A press of it in progress is interrupted; see
    /// [`Self::take_pending`].
    pub fn unregister(&mut self, id: &ShortcutId) -> bool {
        let before = self.bindings.len();
        self.bindings.retain(|(binding, _)| &binding.id != id);
        if self.active.as_ref().is_some_and(|active| active.id() == id) {
            self.interrupt_pending();
        }
        self.bindings.len() != before
    }

    /// Removes every binding and interrupts any press in progress.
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

    /// Ends a press in progress after events may have been missed and forgets passed-through key
    /// state. Keys and buttons already swallowed stay swallowed until their release arrives.
    pub fn interrupt(&mut self, timestamp_ms: u64) -> Option<ShortcutEvent> {
        self.down.forget();
        self.menu_mask_pending.clear();
        let active = self.active.take()?;
        if active.deferred_press_ms().is_some() {
            return None;
        }
        Some(event(active.id(), ShortcutState::Interrupted, timestamp_ms))
    }

    pub fn handle(&mut self, input: InputEvent) -> (Vec<ShortcutEvent>, HookAction) {
        let mut events = Vec::new();
        let action = match input.kind {
            InputKind::KeyDown { key } if key == vk::CAPS_LOCK => {
                self.caps_lock_down(input.timestamp_ms, &mut events)
            }
            InputKind::KeyUp { key } if key == vk::CAPS_LOCK => {
                self.down.caps_lock_down = false;
                self.down.clear_last_if(key);
                HookAction::pass_through()
            }
            InputKind::KeyDown { key } => match modifier_of_key(key) {
                Some(modifier) => {
                    self.modifier_down(key, modifier, input.timestamp_ms, &mut events)
                }
                None => self.key_down(key, input.timestamp_ms, &mut events),
            },
            InputKind::KeyUp { key } => match modifier_of_key(key) {
                Some(modifier) => self.modifier_up(key, modifier, input.timestamp_ms, &mut events),
                None => self.key_up(key, input.timestamp_ms, &mut events),
            },
            InputKind::MouseDown { button } => {
                self.mouse_down(button, input.timestamp_ms, &mut events)
            }
            InputKind::MouseUp { button } => self.mouse_up(button, input.timestamp_ms, &mut events),
            InputKind::Scroll => {
                self.interrupt_modifier_trigger(input.timestamp_ms, &mut events);
                HookAction::pass_through()
            }
        };
        (events, action)
    }

    fn caps_lock_down(&mut self, timestamp_ms: u64, events: &mut Vec<ShortcutEvent>) -> HookAction {
        if self.down.caps_lock_down {
            if self.down.passed_key_still_down(vk::CAPS_LOCK) != Some(false) {
                return HookAction::pass_through();
            }
            self.down.caps_lock_down = false;
        }
        self.down.caps_lock_down = true;
        self.down.last_key_down = Some(vk::CAPS_LOCK);
        self.down.sync_modifiers(Some(vk::CAPS_LOCK));
        self.menu_mask_pending.clear();
        self.interrupt_active(timestamp_ms, events);
        if !self.down.held.is_empty() || !self.down.nothing_else_down(true) {
            return HookAction::pass_through();
        }
        if let Some(id) = self.bound(|trigger| *trigger == Trigger::CapsLock) {
            events.push(event(&id, ShortcutState::Pressed, timestamp_ms));
            events.push(event(&id, ShortcutState::Released, timestamp_ms));
        }
        HookAction::pass_through()
    }

    fn modifier_down(
        &mut self,
        key: VirtualKey,
        modifier: ModifierKey,
        timestamp_ms: u64,
        events: &mut Vec<ShortcutEvent>,
    ) -> HookAction {
        if self.down.held.contains(&modifier) && self.is_active_modifier(modifier) {
            return HookAction::pass_through();
        }
        self.down.sync_modifiers(Some(key));
        if self.down.held.contains(&modifier) {
            if self.down.passed_key_still_down(key) != Some(false) {
                return HookAction::pass_through();
            }
            self.down.held.remove(&modifier);
        }
        self.menu_mask_pending.remove(&modifier);
        self.down.held.insert(modifier);
        self.down.last_key_down = Some(key);
        if self.active.is_some() {
            self.interrupt_active(timestamp_ms, events);
        }
        if self.down.nothing_else_down(false)
            && let Some((id, modifiers, defer)) = self.matching_modifiers()
        {
            let deferred_press_ms = if defer {
                Some(timestamp_ms)
            } else {
                events.push(event(&id, ShortcutState::Pressed, timestamp_ms));
                None
            };
            self.active = Some(Active::Modifiers {
                id,
                modifiers,
                deferred_press_ms,
            });
        }
        HookAction::pass_through()
    }

    fn is_active_modifier(&self, modifier: ModifierKey) -> bool {
        match &self.active {
            Some(Active::Modifiers { modifiers, .. } | Active::Combination { modifiers, .. }) => {
                modifiers.contains(&modifier)
            }
            _ => false,
        }
    }

    fn modifier_up(
        &mut self,
        key: VirtualKey,
        modifier: ModifierKey,
        timestamp_ms: u64,
        events: &mut Vec<ShortcutEvent>,
    ) -> HookAction {
        self.down.held.remove(&modifier);
        self.down.clear_last_if(key);
        self.down.sync_modifiers(Some(key));
        let mut mask_menu = self.menu_mask_pending.remove(&modifier);
        match &self.active {
            Some(Active::Modifiers { modifiers, .. }) if modifiers.contains(&modifier) => {
                let remaining_menu: Vec<ModifierKey> = modifiers
                    .iter()
                    .copied()
                    .filter(|other| {
                        *other != modifier
                            && self.down.held.contains(other)
                            && is_menu_modifier(*other)
                    })
                    .collect();
                self.release_active(timestamp_ms, events);
                if is_menu_modifier(modifier) {
                    mask_menu = true;
                }
                self.menu_mask_pending.extend(remaining_menu);
            }
            Some(Active::Combination { modifiers, .. }) if modifiers.contains(&modifier) => {
                self.release_active(timestamp_ms, events);
            }
            _ => {}
        }
        if mask_menu {
            HookAction::pass_through_with_menu_mask()
        } else {
            HookAction::pass_through()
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

    fn key_down(
        &mut self,
        key: VirtualKey,
        timestamp_ms: u64,
        events: &mut Vec<ShortcutEvent>,
    ) -> HookAction {
        if self.down.swallowed_keys.contains(&key) {
            if self.down.last_key_down == Some(key) {
                return HookAction::swallow();
            }
            self.down.swallowed_keys.remove(&key);
        }
        if self.down.others.contains(&key) {
            if self.down.passed_key_still_down(key) != Some(false) {
                return HookAction::pass_through();
            }
            self.down.others.remove(&key);
        }
        self.down.last_key_down = Some(key);
        self.down.sync_modifiers(None);
        self.interrupt_active(timestamp_ms, events);
        let found = self
            .bindings
            .iter()
            .find_map(|(binding, trigger)| match trigger {
                Trigger::Combination {
                    key: wanted,
                    modifiers,
                } if *wanted == key && self.down.held == *modifiers => {
                    Some((binding.id.clone(), modifiers.clone()))
                }
                _ => None,
            });
        match found {
            Some((id, modifiers)) => {
                for &modifier in &modifiers {
                    if is_menu_modifier(modifier) {
                        self.menu_mask_pending.insert(modifier);
                    }
                }
                events.push(event(&id, ShortcutState::Pressed, timestamp_ms));
                self.active = Some(Active::Combination { id, key, modifiers });
                self.down.swallowed_keys.insert(key);
                HookAction::swallow()
            }
            None => {
                self.menu_mask_pending.clear();
                self.down.others.insert(key);
                HookAction::pass_through()
            }
        }
    }

    fn key_up(
        &mut self,
        key: VirtualKey,
        timestamp_ms: u64,
        events: &mut Vec<ShortcutEvent>,
    ) -> HookAction {
        self.down.others.remove(&key);
        self.down.clear_last_if(key);
        if !self.down.swallowed_keys.remove(&key) {
            return HookAction::pass_through();
        }
        if matches!(&self.active, Some(Active::Combination { key: down, .. }) if *down == key) {
            self.release_active(timestamp_ms, events);
        }
        HookAction::swallow()
    }

    fn mouse_down(
        &mut self,
        button: MouseButton,
        timestamp_ms: u64,
        events: &mut Vec<ShortcutEvent>,
    ) -> HookAction {
        self.down.sync_modifiers(None);
        self.down.swallowed_buttons.remove(&button);
        self.down.buttons.remove(&button);
        let Some(id) = self.bound(|trigger| *trigger == Trigger::MouseButton(button)) else {
            self.interrupt_modifier_trigger(timestamp_ms, events);
            self.down.buttons.insert(button);
            return HookAction::pass_through();
        };
        self.interrupt_active(timestamp_ms, events);
        if !self.down.held.is_empty() || !self.down.nothing_else_down(false) {
            self.down.buttons.insert(button);
            return HookAction::pass_through();
        }
        events.push(event(&id, ShortcutState::Pressed, timestamp_ms));
        self.active = Some(Active::MouseButton { id, button });
        self.down.swallowed_buttons.insert(button);
        HookAction::swallow()
    }

    fn mouse_up(
        &mut self,
        button: MouseButton,
        timestamp_ms: u64,
        events: &mut Vec<ShortcutEvent>,
    ) -> HookAction {
        if !self.down.swallowed_buttons.remove(&button) {
            self.down.buttons.remove(&button);
            return HookAction::pass_through();
        }
        if matches!(&self.active, Some(Active::MouseButton { button: down, .. }) if *down == button)
        {
            self.release_active(timestamp_ms, events);
        }
        HookAction::swallow()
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

    /// Interrupts a modifier-only shortcut when a click or scroll uses the held modifiers (such
    /// as Shift-click or Control-scroll). Combinations with a main key and mouse side buttons
    /// stay active.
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
