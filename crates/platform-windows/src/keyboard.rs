//! Win32 `SendInput` keyboard injection for Ctrl+V paste, Backspace, and `KEYEVENTF_UNICODE`
//! typing.

use std::mem::size_of;

use dictation_types::{AppError, AppResult, PasteShortcut};
use windows_sys::Win32::Foundation::GetLastError;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MAPVK_VK_TO_VSC, MapVirtualKeyW, SendInput,
};

use crate::hook_system::{OWN_EVENT_MARK, is_foreground_current_process};
use crate::insertion_parts::Keyboard;
use crate::keyboard_input::{
    ALL_MODIFIER_VKS, PlannedKey, plan_backspace, plan_paste, plan_unicode_units,
};
use crate::keys::{VirtualKey, vk};

/// Sends synthetic keyboard events to the foreground window via `SendInput`, tagging every event
/// with `OWN_EVENT_MARK` so our own low-level keyboard hook passes it straight through.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemKeyboard;

impl SystemKeyboard {
    fn held_modifiers() -> Vec<VirtualKey> {
        let mut held = Vec::new();
        for &key in ALL_MODIFIER_VKS {
            // SAFETY: `GetAsyncKeyState` is thread-safe and accepts any virtual-key code.
            if unsafe { GetAsyncKeyState(i32::from(key)) < 0 } {
                held.push(key);
            }
        }
        held
    }

    fn map_scan_code(key: VirtualKey) -> u16 {
        if key == vk::UNASSIGNED_MASK {
            return 0;
        }
        // SAFETY: `MapVirtualKeyW` translates any virtual-key code on the current keyboard layout.
        unsafe { MapVirtualKeyW(u32::from(key), MAPVK_VK_TO_VSC) as u16 }
    }

    fn to_input(planned: PlannedKey) -> INPUT {
        let (w_vk, w_scan, dw_flags) = match planned {
            PlannedKey::VirtualKeyDown { key, extended } => {
                let flags = if extended { KEYEVENTF_EXTENDEDKEY } else { 0 };
                (key, Self::map_scan_code(key), flags)
            }
            PlannedKey::VirtualKeyUp { key, extended } => {
                let flags = KEYEVENTF_KEYUP | if extended { KEYEVENTF_EXTENDEDKEY } else { 0 };
                (key, Self::map_scan_code(key), flags)
            }
            PlannedKey::UnicodeDown(unit) => (0, unit, KEYEVENTF_UNICODE),
            PlannedKey::UnicodeUp(unit) => (0, unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP),
        };
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: w_vk,
                    wScan: w_scan,
                    dwFlags: dw_flags,
                    time: 0,
                    dwExtraInfo: OWN_EVENT_MARK,
                },
            },
        }
    }

    fn send_planned(planned: &[PlannedKey], action: &str) -> AppResult<()> {
        if planned.is_empty() {
            return Ok(());
        }
        let inputs: Vec<INPUT> = planned.iter().copied().map(Self::to_input).collect();
        let expected = u32::try_from(inputs.len())
            .map_err(|_| AppError::injection(format!("too many input events to {action}")))?;
        // SAFETY: `inputs` is a contiguous array of `INPUT` structs with exact byte size.
        let sent = unsafe { SendInput(expected, inputs.as_ptr(), size_of::<INPUT>() as i32) };
        if sent != expected {
            let code = unsafe { GetLastError() };
            return Err(AppError::injection(format!(
                "SendInput could not {action} (sent {sent}/{expected}, error {code})"
            )));
        }
        Ok(())
    }
}

impl Keyboard for SystemKeyboard {
    fn goes_to_self(&self) -> bool {
        is_foreground_current_process()
    }

    fn paste(&self, shortcut: PasteShortcut) -> AppResult<()> {
        let held = Self::held_modifiers();
        Self::send_planned(&plan_paste(shortcut, &held), "send paste keys")
    }

    fn backspace(&self) -> AppResult<()> {
        let held = Self::held_modifiers();
        Self::send_planned(&plan_backspace(&held), "send backspace")
    }

    fn type_units(&self, units: &[u16]) -> AppResult<()> {
        let held = Self::held_modifiers();
        Self::send_planned(&plan_unicode_units(units, &held), "type Unicode text")
    }
}
