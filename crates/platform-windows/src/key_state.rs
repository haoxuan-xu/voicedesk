use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;

use crate::input::MouseButton;
use crate::keys::{VirtualKey, mouse_button_vk};
use crate::shortcut_matcher::KeyState;

/// Queries Windows' asynchronous key-state table for passed-through keys and mouse buttons.
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemKeyState;

impl KeyState for SystemKeyState {
    fn key_down(&self, key: VirtualKey) -> bool {
        // SAFETY: `GetAsyncKeyState` is thread-safe and accepts any virtual-key code.
        unsafe { GetAsyncKeyState(i32::from(key)) < 0 }
    }

    fn button_down(&self, button: MouseButton) -> bool {
        self.key_down(mouse_button_vk(button))
    }
}
