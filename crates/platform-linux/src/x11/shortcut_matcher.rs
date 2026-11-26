//! Decides from X11 raw keyboard and pointer events when a shortcut goes down, comes up or is
//! interrupted, and whether a grabbed key or button should be swallowed or replayed.

use std::collections::BTreeSet;

use dictation_types::{
    AppError, AppResult, HotkeyBinding, HotkeyTriggerMode, ModifierKey, ShortcutEvent, ShortcutId,
    ShortcutState,
};

use crate::clock::now_ms;
use crate::x11::grabs::{GrabPlan, ModifierMap};
use crate::x11::input::{Disposition, InputEvent, InputKind};
use crate::x11::keys::{X11Button, X11Keycode, is_scroll_button, kc, sided_modifier_of_keycode};
pub use crate::x11::keys_down::KeyState;
use crate::x11::keys_down::KeysDown;
use crate::x11::trigger::{Active, Trigger};

#[derive(Default)]
pub struct ShortcutMatcher {
    bindings: Vec<(HotkeyBinding, Trigger)>,
    down: KeysDown,
    active: Option<Active>,
    /// Events triggered by binding changes, queued for the caller to deliver.
    pending: Vec<ShortcutEvent>,
}

impl ShortcutMatcher {
    pub fn new() -> Self {
        Self::default()
    }

    /// Attaches a live hardware key/button state reader so a missed release never permanently
    /// wedges lone modifiers, Caps Lock or mouse side buttons.
    pub fn with_key_state(key_state: Box<dyn KeyState>) -> Self {
        Self {
            down: KeysDown::with_key_state(key_state),
            ..Self::default()
        }
    }

    pub fn set_key_state(&mut self, key_state: Option<Box<dyn KeyState>>) {
        self.down.set_key_state(key_state);
    }

    pub fn take_pending(&mut self) -> Vec<ShortcutEvent> {
        std::mem::take(&mut self.pending)
    }

    /// Replaces a binding with the same ID. Refuses bindings that fail validation, bindings X11
    /// cannot watch (such as `Fn`), and bindings on the same keys as another ID. Replacing a
    /// binding with one on the same keys keeps an active press going.
    pub fn register(&mut self, binding: HotkeyBinding) -> AppResult<()> {
        let trigger = Trigger::of(&binding)?;
        if let Some((other, _)) = self
            .bindings
            .iter()
            .find(|(other, existing)| other.id != binding.id && *existing == trigger)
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

    pub fn unregister(&mut self, id: &ShortcutId) -> bool {
        let before = self.bindings.len();
        self.bindings.retain(|(binding, _)| &binding.id != id);
        if self.active.as_ref().is_some_and(|active| active.id() == id) {
            self.interrupt_pending();
        }
        self.bindings.len() != before
    }

    pub fn clear(&mut self) {
        self.bindings.clear();
        self.interrupt_pending();
    }

    pub fn bindings(&self) -> Vec<HotkeyBinding> {
        self.bindings
            .iter()
            .map(|(binding, _)| binding.clone())
            .collect()
    }

    /// Computes the X11 passive key and button grabs needed for the currently registered bindings.
    pub fn grab_plan(&self, modifier_map: &ModifierMap) -> GrabPlan {
        modifier_map.plan_triggers(self.bindings.iter().map(|(_, trigger)| trigger))
    }

    /// Computes passive grabs per binding in registration order so startup and mapping-change
    /// refreshes can skip conflicting bindings without blocking the rest.
    pub fn grab_plans_by_binding(&self, modifier_map: &ModifierMap) -> Vec<(ShortcutId, GrabPlan)> {
        self.bindings
            .iter()
            .map(|(binding, trigger)| {
                (
                    binding.id.clone(),
                    modifier_map.plan_triggers(std::iter::once(trigger)),
                )
            })
            .collect()
    }

    /// Whether a passive `XGrabKey` hit for `keycode` should be swallowed (`ASYNC_KEYBOARD`)
    /// rather than replayed (`REPLAY_KEYBOARD`) to the focused application.
    ///
    /// Handles both standard X server ordering (raw event first, then grabbed core `KeyPress`) and
    /// the reverse ordering by also checking whether the currently held modifiers match a bound
    /// combination on `keycode`.
    pub fn should_swallow_grabbed_key(&self, keycode: X11Keycode) -> bool {
        if self.down.swallowed_keys.contains(&keycode) {
            return true;
        }
        self.bindings.iter().any(|(_, trigger)| {
            matches!(
                trigger,
                Trigger::Combination {
                    keycode: wanted,
                    modifiers,
                } if *wanted == keycode && self.down.held == *modifiers
            )
        })
    }

    /// Whether a passive `XGrabButton` hit for `button` should be swallowed (`ASYNC_POINTER`)
    /// rather than replayed (`REPLAY_POINTER`) to the focused application.
    pub fn should_swallow_grabbed_button(&mut self, button: X11Button) -> bool {
        if self.down.swallowed_buttons.contains(&button) {
            return true;
        }
        self.bound(|trigger| *trigger == Trigger::MouseButton(button))
            .is_some()
            && self.down.held.is_empty()
            && self.down.nothing_else_down()
    }

    /// Ends a press in progress after missed events and forgets tracked keys so the next press is
    /// not blocked. Swallowed keys stay tracked until released.
    pub fn interrupt(&mut self, timestamp_ms: u64) -> Option<ShortcutEvent> {
        self.down.forget();
        let active = self.active.take()?;
        if active.deferred_press_ms().is_some() {
            return None;
        }
        Some(event(active.id(), ShortcutState::Interrupted, timestamp_ms))
    }

    pub fn handle(&mut self, input: InputEvent) -> (Vec<ShortcutEvent>, Disposition) {
        let mut events = Vec::new();
        let disposition = match input.kind {
            InputKind::KeyDown { keycode, repeat } => {
                if let Some(modifier) = sided_modifier_of_keycode(keycode) {
                    self.modifier_down(modifier, repeat, input.timestamp_ms, &mut events);
                    Disposition::PassThrough
                } else if keycode == kc::CAPS_LOCK {
                    self.caps_lock_down(repeat, input.timestamp_ms, &mut events);
                    Disposition::PassThrough
                } else {
                    self.key_down(keycode, repeat, input.timestamp_ms, &mut events)
                }
            }
            InputKind::KeyUp { keycode } => {
                if let Some(modifier) = sided_modifier_of_keycode(keycode) {
                    self.modifier_up(modifier, input.timestamp_ms, &mut events);
                    Disposition::PassThrough
                } else if keycode == kc::CAPS_LOCK {
                    self.caps_lock_up(input.timestamp_ms, &mut events);
                    Disposition::PassThrough
                } else {
                    self.key_up(keycode, input.timestamp_ms, &mut events)
                }
            }
            InputKind::ButtonDown { button } if is_scroll_button(button) => {
                self.interrupt_modifier_trigger(input.timestamp_ms, &mut events);
                Disposition::PassThrough
            }
            InputKind::ButtonUp { button } if is_scroll_button(button) => Disposition::PassThrough,
            InputKind::ButtonDown { button } => {
                self.button_down(button, input.timestamp_ms, &mut events)
            }
            InputKind::ButtonUp { button } => {
                self.button_up(button, input.timestamp_ms, &mut events)
            }
            InputKind::Scroll => {
                self.interrupt_modifier_trigger(input.timestamp_ms, &mut events);
                Disposition::PassThrough
            }
        };
        (events, disposition)
    }

    fn modifier_down(
        &mut self,
        modifier: ModifierKey,
        repeat: bool,
        timestamp_ms: u64,
        events: &mut Vec<ShortcutEvent>,
    ) {
        if repeat {
            return;
        }
        self.down.prune_held(Some(modifier));
        let already_down = !self.down.held.insert(modifier);
        if already_down
            && matches!(
                &self.active,
                Some(Active::Modifiers { modifiers, .. }) if modifiers.contains(&modifier)
            )
        {
            return;
        }
        if self.active.is_some() {
            self.interrupt_active(timestamp_ms, events);
        }
        if self.down.nothing_else_down()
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
    }

    fn modifier_up(
        &mut self,
        modifier: ModifierKey,
        timestamp_ms: u64,
        events: &mut Vec<ShortcutEvent>,
    ) {
        self.down.held.remove(&modifier);
        let should_release = match &self.active {
            Some(Active::Modifiers { modifiers, .. }) => modifiers.contains(&modifier),
            Some(Active::Combination { modifiers, .. }) => modifiers.contains(&modifier),
            _ => false,
        };
        if should_release {
            self.release_active(timestamp_ms, events);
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

    fn caps_lock_down(&mut self, repeat: bool, timestamp_ms: u64, events: &mut Vec<ShortcutEvent>) {
        if repeat {
            return;
        }
        self.down.prune_held(None);
        if matches!(self.active, Some(Active::CapsLock { .. })) {
            return;
        }
        if self.active.is_some() {
            self.interrupt_active(timestamp_ms, events);
            self.down.others.insert(kc::CAPS_LOCK);
            return;
        }
        if self.down.held.is_empty()
            && self.down.nothing_else_down()
            && let Some(id) = self.bound(|trigger| *trigger == Trigger::CapsLock)
        {
            self.active = Some(Active::CapsLock {
                id,
                deferred_press_ms: timestamp_ms,
            });
            return;
        }
        self.down.others.insert(kc::CAPS_LOCK);
    }

    fn caps_lock_up(&mut self, timestamp_ms: u64, events: &mut Vec<ShortcutEvent>) {
        self.down.others.remove(&kc::CAPS_LOCK);
        if matches!(self.active, Some(Active::CapsLock { .. })) {
            self.release_active(timestamp_ms, events);
        }
    }

    fn key_down(
        &mut self,
        keycode: X11Keycode,
        repeat: bool,
        timestamp_ms: u64,
        events: &mut Vec<ShortcutEvent>,
    ) -> Disposition {
        if self.down.swallowed_keys.contains(&keycode) {
            if repeat {
                return Disposition::Swallow;
            }
            self.down.swallowed_keys.remove(&keycode);
        }
        if repeat {
            return Disposition::PassThrough;
        }
        self.down.prune_held(None);
        self.interrupt_active(timestamp_ms, events);
        let found = self
            .bindings
            .iter()
            .find_map(|(binding, trigger)| match trigger {
                Trigger::Combination {
                    keycode: wanted,
                    modifiers,
                } if *wanted == keycode && self.down.held == *modifiers => {
                    Some((binding.id.clone(), modifiers.clone()))
                }
                _ => None,
            });
        match found {
            Some((id, modifiers)) => {
                events.push(event(&id, ShortcutState::Pressed, timestamp_ms));
                self.active = Some(Active::Combination {
                    id,
                    keycode,
                    modifiers,
                });
                self.down.swallowed_keys.insert(keycode);
                Disposition::Swallow
            }
            None => {
                self.down.others.insert(keycode);
                Disposition::PassThrough
            }
        }
    }

    fn key_up(
        &mut self,
        keycode: X11Keycode,
        timestamp_ms: u64,
        events: &mut Vec<ShortcutEvent>,
    ) -> Disposition {
        self.down.others.remove(&keycode);
        if !self.down.swallowed_keys.remove(&keycode) {
            return Disposition::PassThrough;
        }
        if matches!(&self.active, Some(Active::Combination { keycode: down, .. }) if *down == keycode)
        {
            self.release_active(timestamp_ms, events);
        }
        Disposition::Swallow
    }

    fn button_down(
        &mut self,
        button: X11Button,
        timestamp_ms: u64,
        events: &mut Vec<ShortcutEvent>,
    ) -> Disposition {
        self.down.prune_held(None);
        self.down.swallowed_buttons.remove(&button);
        self.down.buttons.remove(&button);
        let Some(id) = self.bound(|trigger| *trigger == Trigger::MouseButton(button)) else {
            self.interrupt_modifier_trigger(timestamp_ms, events);
            self.down.buttons.insert(button);
            return Disposition::PassThrough;
        };
        self.interrupt_active(timestamp_ms, events);
        if !self.down.held.is_empty() || !self.down.nothing_else_down() {
            self.down.buttons.insert(button);
            return Disposition::PassThrough;
        }
        events.push(event(&id, ShortcutState::Pressed, timestamp_ms));
        self.active = Some(Active::MouseButton { id, button });
        self.down.swallowed_buttons.insert(button);
        Disposition::Swallow
    }

    fn button_up(
        &mut self,
        button: X11Button,
        timestamp_ms: u64,
        events: &mut Vec<ShortcutEvent>,
    ) -> Disposition {
        if !self.down.swallowed_buttons.remove(&button) {
            self.down.buttons.remove(&button);
            return Disposition::PassThrough;
        }
        if matches!(&self.active, Some(Active::MouseButton { button: down, .. }) if *down == button)
        {
            self.release_active(timestamp_ms, events);
        }
        Disposition::Swallow
    }

    fn bound(&self, wanted: impl Fn(&Trigger) -> bool) -> Option<ShortcutId> {
        self.bindings
            .iter()
            .find(|(_, trigger)| wanted(trigger))
            .map(|(binding, _)| binding.id.clone())
    }

    fn interrupt_pending(&mut self) {
        let mut events = Vec::new();
        self.interrupt_active(now_ms(), &mut events);
        self.pending.extend(events);
    }

    fn release_active(&mut self, timestamp_ms: u64, events: &mut Vec<ShortcutEvent>) {
        if let Some(active) = self.active.take() {
            if let Some(pressed_at) = active.deferred_press_ms() {
                events.push(event(active.id(), ShortcutState::Pressed, pressed_at));
            }
            events.push(event(active.id(), ShortcutState::Released, timestamp_ms));
        }
    }

    fn interrupt_modifier_trigger(&mut self, timestamp_ms: u64, events: &mut Vec<ShortcutEvent>) {
        if matches!(
            self.active,
            Some(Active::Modifiers { .. } | Active::CapsLock { .. })
        ) {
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
