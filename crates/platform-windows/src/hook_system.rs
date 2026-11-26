//! Thin Win32 helpers shared by the low-level hook loop and text insertion: synthetic event marks,
//! menu-mask injection, self-swallowed liveness probes, last-input queries, and foreground
//! process-elevation inspection.

use std::mem::size_of;
use std::ptr::null_mut;

use windows_sys::Win32::Foundation::{CloseHandle, ERROR_ACCESS_DENIED, GetLastError, HANDLE};
use windows_sys::Win32::Security::{
    GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
};
use windows_sys::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, OpenProcess, OpenProcessToken,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetLastInputInfo, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_KEYUP,
    LASTINPUTINFO, MOUSEEVENTF_MOVE, MOUSEINPUT, SendInput,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

use crate::hook_health::ProbeKind;
use crate::insertion_parts::ProcessElevation;
use crate::keys::vk;

/// `dwExtraInfo` mark for synthetic keyboard events emitted by this package (both Win/Alt
/// menu-mask events and text-injection keystrokes); passed straight through by our keyboard hook
/// without locking or entering the shortcut matcher.
pub(crate) const OWN_EVENT_MARK: usize = 0x5341_5953;

/// `dwExtraInfo` mark for synthetic liveness probes; counted and swallowed by our own hook so no
/// application ever sees them.
pub(crate) const OWN_PROBE_MARK: usize = 0x5341_5954;

fn keyboard_input(vk_code: u16, flags: u32, extra_info: usize) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk_code,
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: extra_info,
            },
        },
    }
}

/// Injects an unassigned virtual key (`0xFF`) down and up so Windows sees an intervening key
/// before Win or Alt releases and does not open the Start menu or focus a window's menu bar.
pub(crate) fn send_menu_mask() {
    let inputs = [
        keyboard_input(vk::UNASSIGNED_MASK, 0, OWN_EVENT_MARK),
        keyboard_input(vk::UNASSIGNED_MASK, KEYEVENTF_KEYUP, OWN_EVENT_MARK),
    ];
    // SAFETY: `inputs` is a contiguous array of `INPUT` structs with exact byte size.
    unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            size_of::<INPUT>() as i32,
        );
    }
}

/// Injects a harmless synthetic event marked with `OWN_PROBE_MARK` to verify the hook is still
/// installed. Our own hook counts and swallows it so no application ever observes it.
pub(crate) fn send_probe(kind: ProbeKind) -> bool {
    let input = match kind {
        ProbeKind::Keyboard => keyboard_input(vk::UNASSIGNED_MASK, KEYEVENTF_KEYUP, OWN_PROBE_MARK),
        ProbeKind::Mouse => INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx: 0,
                    dy: 0,
                    mouseData: 0,
                    dwFlags: MOUSEEVENTF_MOVE,
                    time: 0,
                    dwExtraInfo: OWN_PROBE_MARK,
                },
            },
        },
    };
    // SAFETY: `input` is a valid single `INPUT` struct with exact byte size.
    unsafe { SendInput(1, &input, size_of::<INPUT>() as i32) == 1 }
}

pub(crate) fn last_input_tick() -> Option<u32> {
    let mut info = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: `cbSize` matches `LASTINPUTINFO`.
    let ok = unsafe { GetLastInputInfo(&mut info) != 0 };
    ok.then_some(info.dwTime)
}

pub(crate) fn is_current_process_elevated() -> bool {
    // SAFETY: `GetCurrentProcess` returns a pseudo-handle that must not be closed.
    matches!(
        unsafe { query_process_handle_elevation(GetCurrentProcess()) },
        ProcessElevation::Elevated
    )
}

/// Whether the current foreground window belongs to this process.
pub(crate) fn is_foreground_current_process() -> bool {
    // SAFETY: `GetForegroundWindow` takes no arguments and returns null on secure desktops.
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_null() {
        return false;
    }
    let mut pid = 0u32;
    // SAFETY: `hwnd` is non-null and `pid` is valid writable memory.
    unsafe {
        GetWindowThreadProcessId(hwnd, &mut pid);
    }
    // SAFETY: `GetCurrentProcessId` takes no arguments.
    pid != 0 && pid == unsafe { GetCurrentProcessId() }
}

/// Inspects the elevation status of the process owning the current foreground window via
/// `TokenElevation`.
pub(crate) fn foreground_elevation() -> ProcessElevation {
    // SAFETY: `GetForegroundWindow` takes no arguments and returns null on secure desktops.
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_null() {
        return ProcessElevation::Unavailable;
    }
    let mut pid = 0u32;
    // SAFETY: `hwnd` is non-null and `pid` is valid writable memory.
    unsafe {
        GetWindowThreadProcessId(hwnd, &mut pid);
    }
    if pid == 0 {
        return ProcessElevation::Unavailable;
    }
    // SAFETY: `GetCurrentProcessId` takes no arguments.
    if pid == unsafe { GetCurrentProcessId() } {
        return if is_current_process_elevated() {
            ProcessElevation::Elevated
        } else {
            ProcessElevation::NotElevated
        };
    }
    // SAFETY: `PROCESS_QUERY_LIMITED_INFORMATION` requests read-only query access.
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        let err = unsafe { GetLastError() };
        return if err == ERROR_ACCESS_DENIED {
            ProcessElevation::AccessDenied
        } else {
            ProcessElevation::Unavailable
        };
    }
    let elevation = unsafe { query_process_handle_elevation(process) };
    unsafe {
        CloseHandle(process);
    }
    elevation
}

/// Returns whether a watcher can receive hooks and inject probes for the current foreground
/// window. Returns false on lock/secure desktops or elevated foreground windows so UIPI never
/// causes false `WatchingStopped` reports.
pub(crate) fn foreground_accessible(current_elevated: bool) -> bool {
    // SAFETY: `GetForegroundWindow` returns null when no window has focus (e.g. lock screen).
    if unsafe { GetForegroundWindow() }.is_null() {
        return false;
    }
    if current_elevated {
        return true;
    }
    foreground_elevation() == ProcessElevation::NotElevated
}

unsafe fn query_process_handle_elevation(process: HANDLE) -> ProcessElevation {
    let mut token: HANDLE = null_mut();
    // SAFETY: caller passes a valid process handle.
    if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
        let err = unsafe { GetLastError() };
        return if err == ERROR_ACCESS_DENIED {
            ProcessElevation::AccessDenied
        } else {
            ProcessElevation::Unavailable
        };
    }
    let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
    let mut returned = 0u32;
    // SAFETY: `elevation` buffer length matches `size_of::<TOKEN_ELEVATION>()`.
    let ok = unsafe {
        GetTokenInformation(
            token,
            TokenElevation,
            std::ptr::from_mut(&mut elevation).cast(),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut returned,
        )
    };
    unsafe {
        CloseHandle(token);
    }
    if ok == 0 {
        ProcessElevation::Unavailable
    } else if elevation.TokenIsElevated != 0 {
        ProcessElevation::Elevated
    } else {
        ProcessElevation::NotElevated
    }
}
