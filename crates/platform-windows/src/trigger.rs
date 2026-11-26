use std::collections::BTreeSet;

use dictation_types::{
    AppError, AppResult, HotkeyBinding, HotkeyTriggerMode, ModifierKey, ShortcutId,
};

use crate::input::MouseButton;
use crate::keys::{VirtualKey, mouse_button_of_modifier, virtual_key};

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Trigger {
    /// A key pressed while exactly these modifiers are held. Includes standalone Escape and
    /// function keys (empty `modifiers`).
    Combination {
        key: VirtualKey,
        modifiers: BTreeSet<ModifierKey>,
    },
    /// One or more sided modifiers held together with no main key.
    Modifiers(BTreeSet<ModifierKey>),
    /// Caps Lock pressed on its own. Matches cross-platform behaviour: tap-only, never held.
    CapsLock,
    /// A mouse side button pressed on its own.
    MouseButton(MouseButton),
}

impl Trigger {
    pub(crate) fn of(binding: &HotkeyBinding) -> AppResult<Self> {
        binding.validate()?;
        if binding.modifiers.contains(&ModifierKey::Fn) {
            return Err(AppError::validation(
                "Windows cannot watch the Fn key; keyboards handle it in hardware",
            ));
        }
        let Some(key) = &binding.key else {
            return if binding.modifiers.len() == 1 {
                Self::alone(binding.modifiers[0], binding.trigger_mode)
            } else {
                Self::modifier_chord(&binding.modifiers)
            };
        };
        let key = virtual_key(key).ok_or_else(|| {
            AppError::validation(format!("Windows has no key {key:?} to use in a shortcut"))
        })?;
        if Self::has_standalone_only_modifier(&binding.modifiers) {
            return Err(AppError::validation(
                "on Windows, Caps Lock and the mouse side buttons work only on their own",
            ));
        }
        Ok(Self::Combination {
            key,
            modifiers: binding.modifiers.iter().copied().collect(),
        })
    }

    fn has_standalone_only_modifier(modifiers: &[ModifierKey]) -> bool {
        modifiers.iter().any(|modifier| {
            *modifier == ModifierKey::CapsLock || mouse_button_of_modifier(*modifier).is_some()
        })
    }

    fn modifier_chord(modifiers: &[ModifierKey]) -> AppResult<Self> {
        if Self::has_standalone_only_modifier(modifiers) {
            return Err(AppError::validation(
                "on Windows, Caps Lock and the mouse side buttons work only on their own",
            ));
        }
        Ok(Self::Modifiers(modifiers.iter().copied().collect()))
    }

    fn alone(modifier: ModifierKey, mode: HotkeyTriggerMode) -> AppResult<Self> {
        if modifier == ModifierKey::CapsLock {
            return if mode == HotkeyTriggerMode::HoldToTalk {
                Err(AppError::validation(
                    "Caps Lock cannot be held as a shortcut; use toggle or double-tap",
                ))
            } else {
                Ok(Self::CapsLock)
            };
        }
        let Some(button) = mouse_button_of_modifier(modifier) else {
            return Ok(Self::Modifiers(BTreeSet::from([modifier])));
        };
        if mode == HotkeyTriggerMode::DoubleTapToggle {
            return Err(AppError::validation(
                "double-tap on a mouse side button would keep every single press from the application",
            ));
        }
        Ok(Self::MouseButton(button))
    }

    pub(crate) fn same_keys(&self, other: &Self) -> bool {
        self == other
    }
}

/// The shortcut press currently in progress.
#[derive(Debug)]
pub(crate) enum Active {
    Combination {
        id: ShortcutId,
        key: VirtualKey,
        modifiers: BTreeSet<ModifierKey>,
    },
    Modifiers {
        id: ShortcutId,
        modifiers: BTreeSet<ModifierKey>,
        /// For toggle/double-tap modifier shortcuts, the press is held back until a clean
        /// release confirms no other key or pointer action joined it.
        deferred_press_ms: Option<u64>,
    },
    MouseButton {
        id: ShortcutId,
        button: MouseButton,
    },
}

impl Active {
    pub(crate) fn id(&self) -> &ShortcutId {
        match self {
            Self::Combination { id, .. }
            | Self::Modifiers { id, .. }
            | Self::MouseButton { id, .. } => id,
        }
    }

    pub(crate) fn deferred_press_ms(&self) -> Option<u64> {
        match self {
            Self::Modifiers {
                deferred_press_ms, ..
            } => *deferred_press_ms,
            Self::Combination { .. } | Self::MouseButton { .. } => None,
        }
    }
}
