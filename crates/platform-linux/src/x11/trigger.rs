use std::collections::BTreeSet;

use dictation_types::{
    AppError, AppResult, HotkeyBinding, HotkeyTriggerMode, ModifierKey, ShortcutId,
};

use crate::x11::keys::{X11Button, X11Keycode, keycode_of, mouse_button_of};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Trigger {
    /// A non-modifier key pressed while exactly these sided modifiers are held.
    Combination {
        keycode: X11Keycode,
        modifiers: BTreeSet<ModifierKey>,
    },
    /// One or more left/right modifiers held together with no main key. Observed via XInput2 raw
    /// events only and never swallowed, because passively grabbing modifiers on X11 breaks
    /// ordinary chords. Releasing Super or Alt without an intervening non-modifier key may still
    /// activate the desktop launcher or a window menu bar because X11 has no synchronous
    /// modifier-only suppression hook.
    Modifiers(BTreeSet<ModifierKey>),
    /// Caps Lock pressed on its own. Rejects hold-to-talk for cross-platform consistency; toggle
    /// and double-tap are supported, and it is never swallowed.
    CapsLock,
    /// A mouse side button (8=back, 9=forward) pressed on its own.
    MouseButton(X11Button),
}

impl Trigger {
    pub(crate) fn of(binding: &HotkeyBinding) -> AppResult<Self> {
        binding.validate()?;
        if binding.modifiers.contains(&ModifierKey::Fn) {
            return Err(AppError::validation(
                "Linux X11 cannot watch the Fn key because hardware handles it before the display server",
            ));
        }
        let Some(key) = &binding.key else {
            return if binding.modifiers.len() == 1 {
                Self::alone(binding.modifiers[0], binding.trigger_mode)
            } else {
                Self::modifier_chord(&binding.modifiers)
            };
        };
        let keycode = keycode_of(key).ok_or_else(|| {
            AppError::validation(format!("Linux X11 has no physical key for {key:?}"))
        })?;
        if Self::has_standalone_only_modifier(&binding.modifiers) {
            return Err(AppError::validation(
                "on Linux X11, Caps Lock and mouse side buttons work only on their own",
            ));
        }
        Ok(Self::Combination {
            keycode,
            modifiers: binding.modifiers.iter().copied().collect(),
        })
    }

    fn has_standalone_only_modifier(modifiers: &[ModifierKey]) -> bool {
        modifiers.iter().any(|modifier| {
            *modifier == ModifierKey::CapsLock || mouse_button_of(*modifier).is_some()
        })
    }

    fn modifier_chord(modifiers: &[ModifierKey]) -> AppResult<Self> {
        if Self::has_standalone_only_modifier(modifiers) {
            return Err(AppError::validation(
                "on Linux X11, Caps Lock and mouse side buttons work only on their own",
            ));
        }
        Ok(Self::Modifiers(modifiers.iter().copied().collect()))
    }

    fn alone(modifier: ModifierKey, mode: HotkeyTriggerMode) -> AppResult<Self> {
        if modifier == ModifierKey::CapsLock {
            return if mode == HotkeyTriggerMode::HoldToTalk {
                Err(AppError::validation(
                    "Caps Lock cannot be used with hold-to-talk; use toggle or double-tap instead",
                ))
            } else {
                Ok(Self::CapsLock)
            };
        }
        let Some(button) = mouse_button_of(modifier) else {
            return Ok(Self::Modifiers(BTreeSet::from([modifier])));
        };
        if mode == HotkeyTriggerMode::DoubleTapToggle {
            return Err(AppError::validation(
                "double-tap on a mouse side button would keep every single press from the application",
            ));
        }
        Ok(Self::MouseButton(button))
    }
}

/// The shortcut currently held down.
#[derive(Debug)]
pub(crate) enum Active {
    Combination {
        id: ShortcutId,
        keycode: X11Keycode,
        modifiers: BTreeSet<ModifierKey>,
    },
    Modifiers {
        id: ShortcutId,
        modifiers: BTreeSet<ModifierKey>,
        /// For toggle/double-tap modifier shortcuts, the press is held back until a clean
        /// release confirms no other key or pointer action joined it.
        deferred_press_ms: Option<u64>,
    },
    CapsLock {
        id: ShortcutId,
        /// Caps Lock allows only toggle/double-tap, so it waits for clean release too.
        deferred_press_ms: u64,
    },
    MouseButton {
        id: ShortcutId,
        button: X11Button,
    },
}

impl Active {
    pub(crate) fn id(&self) -> &ShortcutId {
        match self {
            Self::Combination { id, .. }
            | Self::Modifiers { id, .. }
            | Self::CapsLock { id, .. }
            | Self::MouseButton { id, .. } => id,
        }
    }

    pub(crate) fn deferred_press_ms(&self) -> Option<u64> {
        match self {
            Self::Modifiers {
                deferred_press_ms, ..
            } => *deferred_press_ms,
            Self::CapsLock {
                deferred_press_ms, ..
            } => Some(*deferred_press_ms),
            Self::Combination { .. } | Self::MouseButton { .. } => None,
        }
    }
}
