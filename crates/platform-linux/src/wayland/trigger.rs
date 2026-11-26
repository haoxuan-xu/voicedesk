//! Validation, XDG Shortcuts Specification formatting, and shortcut state tracking for the
//! `org.freedesktop.portal.GlobalShortcuts` portal.

use std::collections::BTreeSet;

use dictation_types::{
    AppError, AppResult, HotkeyBinding, HotkeyTriggerMode, KeyCode, ModifierKey, ShortcutEvent,
    ShortcutId, ShortcutState,
};

/// Logical modifier accepted by the XDG Shortcuts Specification, which does not distinguish
/// left and right sides. Ordered canonically for deterministic `preferred_trigger` strings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PortalModifier {
    Ctrl,
    Alt,
    Shift,
    Logo,
}

impl PortalModifier {
    fn xdg_name(self) -> &'static str {
        match self {
            Self::Ctrl => "CTRL",
            Self::Alt => "ALT",
            Self::Shift => "SHIFT",
            Self::Logo => "LOGO",
        }
    }

    fn from_modifier_key(modifier: ModifierKey) -> AppResult<Self> {
        match modifier {
            ModifierKey::LeftControl | ModifierKey::RightControl => Ok(Self::Ctrl),
            ModifierKey::LeftAlt | ModifierKey::RightAlt => Ok(Self::Alt),
            ModifierKey::LeftShift | ModifierKey::RightShift => Ok(Self::Shift),
            ModifierKey::LeftMeta | ModifierKey::RightMeta => Ok(Self::Logo),
            ModifierKey::Fn => Err(AppError::validation(
                "Wayland GlobalShortcuts portal cannot watch the Fn key",
            )),
            ModifierKey::CapsLock => Err(AppError::validation(
                "Wayland GlobalShortcuts portal cannot use Caps Lock as a shortcut modifier",
            )),
            ModifierKey::MouseSideBack | ModifierKey::MouseSideForward => {
                Err(AppError::validation(
                    "Wayland GlobalShortcuts portal does not support mouse side buttons",
                ))
            }
        }
    }
}

/// Normalized portal shortcut trigger encoded per the XDG Shortcuts Specification.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortalTrigger {
    modifiers: BTreeSet<PortalModifier>,
    key_name: String,
    preferred: String,
}

impl PortalTrigger {
    /// Validates `binding` against the capabilities of `org.freedesktop.portal.GlobalShortcuts`
    /// and formats its `preferred_trigger` string.
    ///
    /// Rejects bindings the portal cannot watch: modifier-only shortcuts (single or
    /// multi-modifier, including double-tap toggles), mouse side buttons, `Fn`, `CapsLock`, bare
    /// `Escape`, bindings that list both sides of the same modifier, and keys without an XKB
    /// keysym name.
    pub fn of(binding: &HotkeyBinding) -> AppResult<Self> {
        binding.validate()?;
        if binding.trigger_mode == HotkeyTriggerMode::DoubleTapToggle {
            return Err(AppError::validation(
                "Wayland GlobalShortcuts portal does not support double-tap shortcuts",
            ));
        }
        let Some(key) = &binding.key else {
            return Err(AppError::validation(
                "Wayland GlobalShortcuts portal requires a main key and does not support modifier-only shortcuts",
            ));
        };

        let mut modifiers = BTreeSet::new();
        for &modifier in &binding.modifiers {
            let logical = PortalModifier::from_modifier_key(modifier)?;
            if !modifiers.insert(logical) {
                return Err(AppError::validation(
                    "Wayland GlobalShortcuts portal does not distinguish left and right modifiers",
                ));
            }
        }

        if *key == KeyCode::Escape && modifiers.is_empty() {
            return Err(AppError::validation(
                "Wayland GlobalShortcuts portal does not support standalone Escape shortcuts",
            ));
        }

        let key_name = xkb_keysym_name(key).ok_or_else(|| {
            AppError::validation(format!(
                "Wayland GlobalShortcuts portal has no XKB keysym name for {key:?}"
            ))
        })?;

        let mut parts: Vec<&str> = modifiers.iter().map(|m| m.xdg_name()).collect();
        parts.push(&key_name);
        let preferred = parts.join("+");

        Ok(Self {
            modifiers,
            key_name,
            preferred,
        })
    }

    pub fn modifiers(&self) -> &BTreeSet<PortalModifier> {
        &self.modifiers
    }

    pub fn key_name(&self) -> &str {
        &self.key_name
    }

    pub fn preferred_trigger(&self) -> &str {
        &self.preferred
    }
}

/// Maps platform-neutral keys to XKB keysym names used by the XDG Shortcuts Specification.
pub fn xkb_keysym_name(key: &KeyCode) -> Option<String> {
    match key {
        KeyCode::Space => Some("space".to_owned()),
        KeyCode::Escape => Some("Escape".to_owned()),
        KeyCode::Return => Some("Return".to_owned()),
        KeyCode::Tab => Some("Tab".to_owned()),
        KeyCode::Function(number) if (1..=24).contains(number) => Some(format!("F{number}")),
        KeyCode::Function(_) => None,
        KeyCode::Character(ch) => character_xkb_name(ch.to_ascii_lowercase()),
        KeyCode::Named(name) => named_xkb_name(name).map(ToOwned::to_owned),
    }
}

fn character_xkb_name(ch: char) -> Option<String> {
    if ch.is_ascii_lowercase() || ch.is_ascii_digit() {
        return Some(ch.to_string());
    }
    let name = match ch {
        '-' => "minus",
        '=' => "equal",
        '[' => "bracketleft",
        ']' => "bracketright",
        ';' => "semicolon",
        '\'' => "apostrophe",
        '`' => "grave",
        '\\' => "backslash",
        ',' => "comma",
        '.' => "period",
        '/' => "slash",
        _ => return None,
    };
    Some(name.to_owned())
}

fn named_xkb_name(name: &str) -> Option<&'static str> {
    Some(match name {
        "Backspace" => "BackSpace",
        "Delete" => "Delete",
        "Insert" => "Insert",
        "Home" => "Home",
        "End" => "End",
        "PageUp" => "Page_Up",
        "PageDown" => "Page_Down",
        "ArrowLeft" => "Left",
        "ArrowRight" => "Right",
        "ArrowUp" => "Up",
        "ArrowDown" => "Down",
        "PrintScreen" => "Print",
        "ScrollLock" => "Scroll_Lock",
        "Pause" => "Pause",
        "ContextMenu" => "Menu",
        "Help" => "Help",
        _ => return None,
    })
}

/// Portal-side status for one registered shortcut, including the desktop environment's latest
/// human-readable trigger description after `BindShortcuts` or `ShortcutsChanged`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortalShortcutInfo {
    pub id: ShortcutId,
    pub preferred_trigger: String,
    pub trigger_description: Option<String>,
    pub active_in_portal: bool,
}

/// One shortcut entry reported by the portal in `BindShortcuts` results or `ShortcutsChanged`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PortalShortcutUpdate {
    pub id: String,
    /// `Some(Some(desc))` when `trigger_description` was present and non-empty, `Some(None)`
    /// when `trigger_description` was present and empty (cleared in desktop settings), and
    /// `None` when the portal omitted the `trigger_description` key.
    pub trigger_description: Option<Option<String>>,
}

impl PortalShortcutUpdate {
    pub fn bound(id: impl Into<String>, trigger_description: impl Into<String>) -> Self {
        let desc = trigger_description.into();
        let trimmed = desc.trim();
        let value = (!trimmed.is_empty()).then(|| trimmed.to_owned());
        Self {
            id: id.into(),
            trigger_description: Some(value),
        }
    }

    pub fn unbound(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            trigger_description: Some(None),
        }
    }

    pub fn without_description(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            trigger_description: None,
        }
    }
}

/// Specification passed to `GlobalShortcuts.BindShortcuts` for one binding.
#[cfg(target_os = "linux")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BindSpec {
    pub(crate) id: String,
    pub(crate) description: String,
    pub(crate) preferred_trigger: String,
}

struct Entry {
    binding: HotkeyBinding,
    trigger: PortalTrigger,
    trigger_description: Option<String>,
    active_in_portal: bool,
}

/// Pure state machine for registered portal bindings, active presses and `ShortcutsChanged`.
#[derive(Default)]
pub(crate) struct PortalShortcutState {
    entries: Vec<Entry>,
    active: Option<ShortcutId>,
}

impl PortalShortcutState {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Registers or replaces a binding. Returns `(needs_rebind, interrupted_event)`.
    pub(crate) fn register(
        &mut self,
        binding: HotkeyBinding,
        timestamp_ms: u64,
    ) -> AppResult<(bool, Option<ShortcutEvent>)> {
        let trigger = PortalTrigger::of(&binding)?;
        if let Some(other) = self
            .entries
            .iter()
            .find(|entry| entry.binding.id != binding.id && entry.trigger == trigger)
        {
            return Err(AppError::already_exists(format!(
                "shortcut '{}' already uses these keys ({})",
                other.binding.id,
                trigger.preferred_trigger()
            )));
        }
        if let Some(existing) = self
            .entries
            .iter_mut()
            .find(|entry| entry.binding.id == binding.id)
        {
            if existing.trigger == trigger {
                existing.binding = binding;
                return Ok((false, None));
            }
            let interrupted = self.interrupt_if_active(&binding.id, timestamp_ms);
            if let Some(slot) = self
                .entries
                .iter_mut()
                .find(|entry| entry.binding.id == binding.id)
            {
                slot.binding = binding;
                slot.trigger = trigger;
                slot.trigger_description = None;
                slot.active_in_portal = true;
            }
            return Ok((true, interrupted));
        }

        self.entries.push(Entry {
            binding,
            trigger,
            trigger_description: None,
            active_in_portal: true,
        });
        Ok((true, None))
    }

    /// Removes a binding by ID. Returns `(removed, interrupted_event)`.
    pub(crate) fn unregister(
        &mut self,
        id: &ShortcutId,
        timestamp_ms: u64,
    ) -> (bool, Option<ShortcutEvent>) {
        let before = self.entries.len();
        self.entries.retain(|entry| &entry.binding.id != id);
        let removed = self.entries.len() != before;
        let interrupted = if removed {
            self.interrupt_if_active(id, timestamp_ms)
        } else {
            None
        };
        (removed, interrupted)
    }

    /// Clears all bindings. Returns `(had_any, interrupted_event)`.
    pub(crate) fn clear(&mut self, timestamp_ms: u64) -> (bool, Option<ShortcutEvent>) {
        let had_any = !self.entries.is_empty();
        self.entries.clear();
        let interrupted = self.interrupt(timestamp_ms);
        (had_any, interrupted)
    }

    pub(crate) fn bindings(&self) -> Vec<HotkeyBinding> {
        self.entries
            .iter()
            .map(|entry| entry.binding.clone())
            .collect()
    }

    #[cfg(target_os = "linux")]
    pub(crate) fn bind_specs(
        &self,
        describe: Option<&(dyn Fn(&ShortcutId) -> String + Send + Sync)>,
    ) -> Vec<BindSpec> {
        self.entries
            .iter()
            .map(|entry| {
                let description = describe
                    .map(|resolve| resolve(&entry.binding.id))
                    .map(|text| text.trim().to_owned())
                    .filter(|text| !text.is_empty())
                    .unwrap_or_else(|| entry.binding.id.as_str().to_owned());
                BindSpec {
                    id: entry.binding.id.as_str().to_owned(),
                    description,
                    preferred_trigger: entry.trigger.preferred_trigger().to_owned(),
                }
            })
            .collect()
    }

    pub(crate) fn portal_shortcuts(&self) -> Vec<PortalShortcutInfo> {
        self.entries
            .iter()
            .map(|entry| PortalShortcutInfo {
                id: entry.binding.id.clone(),
                preferred_trigger: entry.trigger.preferred_trigger().to_owned(),
                trigger_description: entry.trigger_description.clone(),
                active_in_portal: entry.active_in_portal,
            })
            .collect()
    }

    /// Marks every currently registered binding as active in the portal when a portal omits the
    /// optional `shortcuts` array in `BindShortcuts` results.
    #[cfg(target_os = "linux")]
    pub(crate) fn mark_all_portal_active(&mut self) {
        for entry in &mut self.entries {
            entry.active_in_portal = true;
        }
    }

    /// Applies the shortcut set reported by `BindShortcuts` or `ShortcutsChanged`.
    ///
    /// Interrupts an in-progress press if its binding was removed, cleared, or had its desktop
    /// trigger description changed while held.
    pub(crate) fn apply_portal_shortcuts(
        &mut self,
        updates: &[PortalShortcutUpdate],
        timestamp_ms: u64,
    ) -> Option<ShortcutEvent> {
        let mut interrupt_active = false;
        for entry in &mut self.entries {
            let is_active = self.active.as_ref() == Some(&entry.binding.id);
            match updates
                .iter()
                .find(|item| item.id == entry.binding.id.as_str())
            {
                Some(update) => {
                    let (now_active, next_desc) = match &update.trigger_description {
                        Some(Some(desc)) => (true, Some(desc.clone())),
                        Some(None) => (false, None),
                        None => (true, entry.trigger_description.clone()),
                    };
                    let changed_desc = entry.trigger_description.is_some()
                        && entry.trigger_description != next_desc;
                    if is_active && (!now_active || changed_desc) {
                        interrupt_active = true;
                    }
                    entry.active_in_portal = now_active;
                    entry.trigger_description = next_desc;
                }
                None => {
                    if is_active {
                        interrupt_active = true;
                    }
                    entry.active_in_portal = false;
                    entry.trigger_description = None;
                }
            }
        }
        if interrupt_active {
            self.interrupt(timestamp_ms)
        } else {
            None
        }
    }

    /// Processes a portal `Activated` signal for `id`.
    pub(crate) fn on_activated(&mut self, id: &str, timestamp_ms: u64) -> Vec<ShortcutEvent> {
        let Some(binding_id) = self
            .entries
            .iter()
            .find(|entry| entry.binding.id.as_str() == id && entry.active_in_portal)
            .map(|entry| entry.binding.id.clone())
        else {
            return Vec::new();
        };
        if self.active.as_ref() == Some(&binding_id) {
            return Vec::new();
        }
        let mut events = Vec::new();
        if let Some(prev) = self.active.take() {
            events.push(ShortcutEvent {
                binding_id: prev,
                state: ShortcutState::Interrupted,
                timestamp_ms,
            });
        }
        self.active = Some(binding_id.clone());
        events.push(ShortcutEvent {
            binding_id,
            state: ShortcutState::Pressed,
            timestamp_ms,
        });
        events
    }

    /// Processes a portal `Deactivated` signal for `id`.
    pub(crate) fn on_deactivated(&mut self, id: &str, timestamp_ms: u64) -> Option<ShortcutEvent> {
        if self
            .active
            .as_ref()
            .is_some_and(|active| active.as_str() == id)
        {
            let binding_id = self.active.take()?;
            return Some(ShortcutEvent {
                binding_id,
                state: ShortcutState::Released,
                timestamp_ms,
            });
        }
        None
    }

    /// Interrupts any press currently in progress.
    pub(crate) fn interrupt(&mut self, timestamp_ms: u64) -> Option<ShortcutEvent> {
        self.active.take().map(|binding_id| ShortcutEvent {
            binding_id,
            state: ShortcutState::Interrupted,
            timestamp_ms,
        })
    }

    fn interrupt_if_active(&mut self, id: &ShortcutId, timestamp_ms: u64) -> Option<ShortcutEvent> {
        if self.active.as_ref() == Some(id) {
            self.interrupt(timestamp_ms)
        } else {
            None
        }
    }
}
