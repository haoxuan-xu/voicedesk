//! Installs `WH_KEYBOARD_LL` and `WH_MOUSE_LL` on a dedicated message-loop thread. Hook
//! callbacks only run the matcher and push notices onto a channel so they stay well below
//! Windows' `LowLevelHooksTimeout`.

use std::cell::Cell;
use std::mem::zeroed;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};

use dictation_types::{AppError, AppResult};
use windows_sys::Win32::Foundation::{GetLastError, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetMessageW, HC_ACTION, KBDLLHOOKSTRUCT, KillTimer, LLKHF_EXTENDED, MSG,
    MSLLHOOKSTRUCT, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, SetTimer, SetWindowsHookExW,
    UnhookWindowsHookEx, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_QUIT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_TIMER, WM_XBUTTONDOWN,
    WM_XBUTTONUP, XBUTTON1, XBUTTON2,
};

use crate::clock::now_ms;
use crate::config::HotkeyTuning;
use crate::hook_health::{HealthAction, HookHealth, ProbeKind};
use crate::hook_stop::stop_hook_thread;
use crate::hook_system::{
    OWN_EVENT_MARK, OWN_PROBE_MARK, foreground_accessible, is_current_process_elevated,
    last_input_tick, send_menu_mask, send_probe,
};
use crate::hotkeys::Shared;
use crate::input::{Disposition, HookAction, InputEvent, InputKind, MouseButton};
use crate::keys::normalize_virtual_key;

/// Bit shift to extract the high word (`HIWORD`) from `MSLLHOOKSTRUCT.mouseData`.
const HIWORD_SHIFT: u32 = 16;

struct HookContext {
    shared: Arc<Shared>,
    keyboard_events: AtomicU64,
    mouse_events: AtomicU64,
}

thread_local! {
    /// Low-level hooks run on the thread that installed them and accept no user-data pointer, so
    /// the hook thread stores its context pointer here for the lifetime of the installed hooks.
    static HOOK_CONTEXT: Cell<*const HookContext> = const { Cell::new(null()) };
}

struct ThreadContextGuard(*mut HookContext);

impl ThreadContextGuard {
    fn install(context: HookContext) -> Self {
        let ptr = Box::into_raw(Box::new(context));
        HOOK_CONTEXT.with(|slot| slot.set(ptr));
        Self(ptr)
    }

    fn as_ref(&self) -> &HookContext {
        // SAFETY: `self.0` was allocated in `install` and remains valid until `Drop`.
        unsafe { &*self.0 }
    }
}

impl Drop for ThreadContextGuard {
    fn drop(&mut self) {
        HOOK_CONTEXT.with(|slot| slot.set(null()));
        // SAFETY: hooks are unhooked before this guard drops, so callbacks can no longer run.
        drop(unsafe { Box::from_raw(self.0) });
    }
}

/// Running low-level keyboard and mouse hooks on a dedicated message-loop thread. Dropping it
/// signals the thread to exit, unhooks both hooks, and waits for the thread to finish.
pub(crate) struct HookLoop {
    stop: Arc<AtomicBool>,
    thread_id: u32,
    thread: Option<JoinHandle<()>>,
}

impl HookLoop {
    pub(crate) fn start(shared: Arc<Shared>, tuning: HotkeyTuning) -> AppResult<Self> {
        let stop = Arc::new(AtomicBool::new(false));
        let (started_tx, started_rx) = mpsc::channel();
        let thread_stop = Arc::clone(&stop);
        let thread = thread::Builder::new()
            .name("shortcut-watcher".to_owned())
            .spawn(move || run(shared, tuning, thread_stop, started_tx))
            .map_err(|err| {
                AppError::hotkey(format!("could not start watching the keyboard: {err}"))
            })?;
        match started_rx.recv() {
            Ok(Ok(thread_id)) => Ok(Self {
                stop,
                thread_id,
                thread: Some(thread),
            }),
            Ok(Err(err)) => {
                let _ = thread.join();
                Err(err)
            }
            Err(_) => {
                let _ = thread.join();
                Err(AppError::hotkey(
                    "the keyboard watcher stopped before it started",
                ))
            }
        }
    }
}

impl Drop for HookLoop {
    fn drop(&mut self) {
        let Some(thread) = self.thread.take() else {
            self.stop.store(true, Ordering::Release);
            return;
        };
        let thread_id = self.thread_id;
        stop_hook_thread(&self.stop, thread, || {
            // SAFETY: `thread_id` belongs to the watcher thread whose message queue was created
            unsafe {
                PostThreadMessageW(thread_id, WM_QUIT, 0, 0);
            }
        });
    }
}

fn run(
    shared: Arc<Shared>,
    tuning: HotkeyTuning,
    stop: Arc<AtomicBool>,
    started: mpsc::Sender<AppResult<u32>>,
) {
    let watcher = Arc::clone(&shared);
    // SAFETY: `MSG` is a plain C struct; `PeekMessageW` with `PM_NOREMOVE` creates the queue.
    let mut msg: MSG = unsafe { zeroed() };
    unsafe {
        PeekMessageW(&mut msg, null_mut(), 0, 0, PM_NOREMOVE);
    }

    let guard = ThreadContextGuard::install(HookContext {
        shared,
        keyboard_events: AtomicU64::new(0),
        mouse_events: AtomicU64::new(0),
    });
    let context = guard.as_ref();

    // SAFETY: passing null retrieves the current executable's module handle.
    let module = unsafe { GetModuleHandleW(null()) };
    // SAFETY: callbacks match `HOOKPROC` and TLS context outlives the hooks.
    let keyboard_hook =
        unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), module, 0) };
    if keyboard_hook.is_null() {
        let code = unsafe { GetLastError() };
        let _ = started.send(Err(AppError::hotkey(format!(
            "could not install Windows keyboard hook (error {code})"
        ))));
        return;
    }

    // SAFETY: callbacks match `HOOKPROC` and TLS context outlives the hooks.
    let mouse_hook = unsafe { SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_proc), module, 0) };
    if mouse_hook.is_null() {
        let code = unsafe { GetLastError() };
        unsafe {
            UnhookWindowsHookEx(keyboard_hook);
        }
        let _ = started.send(Err(AppError::hotkey(format!(
            "could not install Windows mouse hook (error {code})"
        ))));
        return;
    }

    let interval_ms = u32::try_from(tuning.hook_health_check_interval_ms).unwrap_or(u32::MAX);
    // SAFETY: a thread timer (`hwnd == null`) delivers `WM_TIMER` directly to `GetMessageW`.
    let timer_id = unsafe { SetTimer(null_mut(), 0, interval_ms, None) };
    let current_elevated = is_current_process_elevated();
    let thread_id = unsafe { GetCurrentThreadId() };
    let _ = started.send(Ok(thread_id));

    let mut health = HookHealth::new(tuning, now_ms());
    while !stop.load(Ordering::Acquire) {
        // SAFETY: `msg` is valid writable memory on the hook thread.
        let status = unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) };
        if status <= 0 {
            break;
        }
        if msg.message == WM_TIMER
            && timer_id != 0
            && msg.wParam == timer_id
            && check_hook_health(context, &mut health, current_elevated)
        {
            break;
        }
    }

    if timer_id != 0 {
        unsafe {
            KillTimer(null_mut(), timer_id);
        }
    }
    unsafe {
        UnhookWindowsHookEx(mouse_hook);
        UnhookWindowsHookEx(keyboard_hook);
    }
    drop(guard);

    if !stop.load(Ordering::Acquire) {
        watcher.watching_stopped(now_ms());
    }
}

fn check_hook_health(
    context: &HookContext,
    health: &mut HookHealth,
    current_elevated: bool,
) -> bool {
    let now = now_ms();
    let keyboard_count = context.keyboard_events.load(Ordering::Relaxed);
    let mouse_count = context.mouse_events.load(Ordering::Relaxed);
    let accessible = foreground_accessible(current_elevated);
    match health.poll(
        now,
        last_input_tick(),
        accessible,
        keyboard_count,
        mouse_count,
    ) {
        HealthAction::None => false,
        HealthAction::HookRemoved => true,
        HealthAction::SendProbe(kind) => {
            let before = match kind {
                ProbeKind::Keyboard => context.keyboard_events.load(Ordering::Relaxed),
                ProbeKind::Mouse => context.mouse_events.load(Ordering::Relaxed),
            };
            if send_probe(kind) {
                let after = match kind {
                    ProbeKind::Keyboard => context.keyboard_events.load(Ordering::Relaxed),
                    ProbeKind::Mouse => context.mouse_events.load(Ordering::Relaxed),
                };
                health.record_probe_sent(kind, now, before, after, last_input_tick());
            }
            false
        }
    }
}

fn with_context<R>(f: impl FnOnce(&HookContext) -> R) -> Option<R> {
    let ptr = HOOK_CONTEXT.with(Cell::get);
    if ptr.is_null() {
        return None;
    }
    // SAFETY: `HOOK_CONTEXT` points to the `HookContext` alive on this thread while hooks are set.
    Some(f(unsafe { &*ptr }))
}

unsafe extern "system" fn keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code != HC_ACTION as i32 || lparam == 0 {
        return unsafe { CallNextHookEx(null_mut(), code, wparam, lparam) };
    }
    // SAFETY: Windows guarantees `lparam` points to a valid `KBDLLHOOKSTRUCT` for `HC_ACTION`.
    let kb = unsafe { &*(lparam as *const KBDLLHOOKSTRUCT) };
    if kb.dwExtraInfo == OWN_PROBE_MARK {
        let _ = with_context(|ctx| ctx.keyboard_events.fetch_add(1, Ordering::Relaxed));
        return 1;
    }
    if kb.dwExtraInfo == OWN_EVENT_MARK {
        return unsafe { CallNextHookEx(null_mut(), code, wparam, lparam) };
    }

    let action = catch_unwind(AssertUnwindSafe(|| {
        with_context(|ctx| {
            ctx.keyboard_events.fetch_add(1, Ordering::Relaxed);
            let down = match wparam as u32 {
                WM_KEYDOWN | WM_SYSKEYDOWN => true,
                WM_KEYUP | WM_SYSKEYUP => false,
                _ => return HookAction::pass_through(),
            };
            let extended = kb.flags & LLKHF_EXTENDED != 0;
            let Some(key) = normalize_virtual_key(kb.vkCode, kb.scanCode, extended) else {
                return HookAction::pass_through();
            };
            let kind = if down {
                InputKind::KeyDown { key }
            } else {
                InputKind::KeyUp { key }
            };
            ctx.shared.handle(InputEvent::new(kind, now_ms()))
        })
        .unwrap_or_else(HookAction::pass_through)
    }))
    .unwrap_or_else(|_| HookAction::pass_through());

    if action.mask_menu {
        send_menu_mask();
    }
    match action.disposition {
        Disposition::Swallow => 1,
        Disposition::PassThrough => unsafe { CallNextHookEx(null_mut(), code, wparam, lparam) },
    }
}

unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code != HC_ACTION as i32 || lparam == 0 {
        return unsafe { CallNextHookEx(null_mut(), code, wparam, lparam) };
    }
    // SAFETY: Windows guarantees `lparam` points to a valid `MSLLHOOKSTRUCT` for `HC_ACTION`.
    let ms = unsafe { &*(lparam as *const MSLLHOOKSTRUCT) };
    if ms.dwExtraInfo == OWN_PROBE_MARK {
        let _ = with_context(|ctx| ctx.mouse_events.fetch_add(1, Ordering::Relaxed));
        return 1;
    }

    let message = wparam as u32;
    if message == WM_MOUSEMOVE {
        let _ = with_context(|ctx| ctx.mouse_events.fetch_add(1, Ordering::Relaxed));
        return unsafe { CallNextHookEx(null_mut(), code, wparam, lparam) };
    }

    let action = catch_unwind(AssertUnwindSafe(|| {
        with_context(|ctx| {
            ctx.mouse_events.fetch_add(1, Ordering::Relaxed);
            let Some(kind) = mouse_input_kind(message, ms.mouseData) else {
                return HookAction::pass_through();
            };
            ctx.shared.handle(InputEvent::new(kind, now_ms()))
        })
        .unwrap_or_else(HookAction::pass_through)
    }))
    .unwrap_or_else(|_| HookAction::pass_through());

    match action.disposition {
        Disposition::Swallow => 1,
        Disposition::PassThrough => unsafe { CallNextHookEx(null_mut(), code, wparam, lparam) },
    }
}

fn mouse_input_kind(message: u32, mouse_data: u32) -> Option<InputKind> {
    Some(match message {
        WM_LBUTTONDOWN => InputKind::MouseDown {
            button: MouseButton::Left,
        },
        WM_LBUTTONUP => InputKind::MouseUp {
            button: MouseButton::Left,
        },
        WM_RBUTTONDOWN => InputKind::MouseDown {
            button: MouseButton::Right,
        },
        WM_RBUTTONUP => InputKind::MouseUp {
            button: MouseButton::Right,
        },
        WM_MBUTTONDOWN => InputKind::MouseDown {
            button: MouseButton::Middle,
        },
        WM_MBUTTONUP => InputKind::MouseUp {
            button: MouseButton::Middle,
        },
        WM_XBUTTONDOWN => InputKind::MouseDown {
            button: xbutton(mouse_data)?,
        },
        WM_XBUTTONUP => InputKind::MouseUp {
            button: xbutton(mouse_data)?,
        },
        WM_MOUSEWHEEL | WM_MOUSEHWHEEL => InputKind::Scroll,
        _ => return None,
    })
}

fn xbutton(mouse_data: u32) -> Option<MouseButton> {
    match (mouse_data >> HIWORD_SHIFT) as u16 {
        XBUTTON1 => Some(MouseButton::SideBack),
        XBUTTON2 => Some(MouseButton::SideForward),
        _ => None,
    }
}
