//! Dedicated message-only (`HWND_MESSAGE`) window thread that owns the Windows clipboard and
//! answers delayed-rendering (`WM_RENDERFORMAT`, `WM_RENDERALLFORMATS`) and ownership-change
//! (`WM_DESTROYCLIPBOARD`) messages independently of any host UI thread.

use std::cell::{Cell, RefCell};
use std::mem::{size_of, zeroed};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};

use dictation_types::{AppError, AppResult};
use windows_sys::Win32::Foundation::{GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::System::DataExchange::{EmptyClipboard, GetClipboardOwner};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GWLP_USERDATA, GetMessageW,
    GetWindowLongPtrW, HWND_MESSAGE, MSG, PostMessageW, PostQuitMessage, RegisterClassExW,
    SetWindowLongPtrW, TranslateMessage, UnregisterClassW, WM_APP, WM_CLOSE, WM_DESTROY,
    WM_DESTROYCLIPBOARD, WM_RENDERALLFORMATS, WM_RENDERFORMAT, WNDCLASSEXW,
};

use crate::clipboard::{ClipboardCommand, ClipboardWorkerHandle, RetryConfig};
use crate::clipboard_contents::{ClipboardContents, encode_utf16_nul};
use crate::clipboard_formats_data::cf;
use crate::clipboard_win32::{
    ClipboardLock, RegisteredFormats, read_snapshot, set_clipboard_bytes, set_clipboard_delayed,
    wide_null, write_entries,
};
use crate::insertion_parts::{OwnershipToken, TextOffer};

const WM_CLIPBOARD_CMD: u32 = WM_APP + 1;

static NEXT_CLASS_ID: AtomicU64 = AtomicU64::new(1);

struct ActiveOffer {
    token: OwnershipToken,
    text: String,
    offer: Arc<TextOffer>,
    rendered: bool,
}

/// Thread-private state attached to the message-only clipboard owner window. Interior borrows
/// are never held across Win32 calls because `EmptyClipboard`, `GetClipboardData`, and
/// `DestroyWindow` synchronously re-enter `owner_wnd_proc`.
struct OwnerState {
    hwnd: HWND,
    formats: RegisteredFormats,
    retry: Arc<RetryConfig>,
    next_token: Cell<u64>,
    emptying_self: Cell<bool>,
    active: RefCell<Option<ActiveOffer>>,
}

impl OwnerState {
    fn new(hwnd: HWND, retry: Arc<RetryConfig>) -> Self {
        Self {
            hwnd,
            formats: RegisteredFormats::register(),
            retry,
            next_token: Cell::new(1),
            emptying_self: Cell::new(false),
            active: RefCell::new(None),
        }
    }

    fn open_clipboard(&self) -> AppResult<ClipboardLock> {
        let (attempts, interval_ms) = self.retry.load();
        ClipboardLock::open(self.hwnd, attempts, interval_ms)
    }

    fn empty_clipboard(&self) -> AppResult<()> {
        self.emptying_self.set(true);
        // SAFETY: caller holds `ClipboardLock`. Synchronous `WM_DESTROYCLIPBOARD` sees
        let ok = unsafe { EmptyClipboard() };
        self.emptying_self.set(false);
        if ok == 0 {
            let err = unsafe { GetLastError() };
            return Err(AppError::injection(format!(
                "EmptyClipboard failed (error {err})"
            )));
        }
        Ok(())
    }

    fn handle_command(&self, command: ClipboardCommand) {
        match command {
            ClipboardCommand::Snapshot { reply } => {
                let result = self.open_clipboard().and_then(|_lock| read_snapshot());
                let _ = reply.send(result);
            }
            ClipboardCommand::OfferText { text, offer, reply } => {
                let _ = reply.send(self.handle_offer_text(text, offer));
            }
            ClipboardCommand::WriteText {
                text,
                transient,
                reply,
            } => {
                let _ = reply.send(self.handle_write_text(text, transient));
            }
            ClipboardCommand::Restore {
                contents,
                expected,
                reply,
            } => {
                let _ = reply.send(self.handle_restore(&contents, expected));
            }
        }
    }

    fn handle_offer_text(&self, text: String, offer: Arc<TextOffer>) -> AppResult<OwnershipToken> {
        let _lock = self.open_clipboard()?;
        let _previous = self.active.borrow_mut().take();
        self.empty_clipboard()?;
        set_clipboard_delayed(cf::UNICODETEXT)?;
        self.formats.write_transient_markers();

        let id = self.next_token.get();
        self.next_token.set(id + 1);
        let token = OwnershipToken(id);
        *self.active.borrow_mut() = Some(ActiveOffer {
            token,
            text,
            offer,
            rendered: false,
        });
        Ok(token)
    }

    fn handle_write_text(&self, text: String, transient: bool) -> AppResult<()> {
        let _lock = self.open_clipboard()?;
        let previous = self.active.borrow_mut().take();
        self.empty_clipboard()?;
        let write_result = set_clipboard_bytes(cf::UNICODETEXT, &encode_utf16_nul(&text));
        if write_result.is_ok() && transient {
            self.formats.write_transient_markers();
        }
        drop(_lock);
        if let Some(prev) = previous {
            prev.offer.note_replaced();
        }
        write_result
    }

    fn handle_restore(
        &self,
        contents: &ClipboardContents,
        expected: Option<OwnershipToken>,
    ) -> AppResult<bool> {
        if let Some(token) = expected
            && !self.matches_active_offer(token)
        {
            return Ok(false);
        }
        let _lock = self.open_clipboard()?;
        if let Some(token) = expected {
            // SAFETY: `GetClipboardOwner` takes no arguments.
            let still_owner = unsafe { GetClipboardOwner() } == self.hwnd;
            if !still_owner || !self.matches_active_offer(token) {
                return Ok(false);
            }
        }
        let _previous = self.active.borrow_mut().take();
        self.empty_clipboard()?;
        if !contents.is_empty() {
            write_entries(&contents.entries)?;
            self.formats.write_history_exclusion();
        }
        Ok(true)
    }

    fn matches_active_offer(&self, token: OwnershipToken) -> bool {
        self.active
            .borrow()
            .as_ref()
            .is_some_and(|active| active.token == token && !active.offer.news().replaced)
    }

    fn handle_render_format(&self, format_id: u32) {
        if format_id != cf::UNICODETEXT {
            return;
        }
        let snapshot = self
            .active
            .borrow()
            .as_ref()
            .map(|active| (active.token, active.text.clone(), Arc::clone(&active.offer)));
        let Some((token, text, offer)) = snapshot else {
            return;
        };
        if set_clipboard_bytes(cf::UNICODETEXT, &encode_utf16_nul(&text)).is_ok() {
            if let Some(active) = self.active.borrow_mut().as_mut()
                && active.token == token
            {
                active.rendered = true;
            }
            offer.note_read();
        }
    }

    fn handle_render_all_formats(&self) {
        let pending = self
            .active
            .borrow()
            .as_ref()
            .and_then(|active| (!active.rendered).then(|| (active.token, active.text.clone())));
        let Some((token, text)) = pending else {
            return;
        };
        let Ok(_lock) = self.open_clipboard() else {
            return;
        };
        if unsafe { GetClipboardOwner() } != self.hwnd {
            return;
        }
        if set_clipboard_bytes(cf::UNICODETEXT, &encode_utf16_nul(&text)).is_ok()
            && let Some(active) = self.active.borrow_mut().as_mut()
            && active.token == token
        {
            active.rendered = true;
        }
    }

    fn handle_destroy_clipboard(&self) {
        if self.emptying_self.get() {
            return;
        }
        let replaced = self.active.borrow_mut().take();
        if let Some(active) = replaced {
            active.offer.note_replaced();
        }
    }
}

pub struct ClipboardWorker {
    hwnd_raw: usize,
    sender: Option<mpsc::Sender<ClipboardCommand>>,
    thread: Option<JoinHandle<()>>,
}

impl ClipboardWorker {
    pub(crate) fn start(retry: Arc<RetryConfig>) -> AppResult<Self> {
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (started_tx, started_rx) = mpsc::sync_channel::<AppResult<usize>>(1);
        let thread = thread::Builder::new()
            .name("clipboard-owner".to_owned())
            .spawn(move || run_owner_loop(retry, cmd_rx, started_tx))
            .map_err(|err| {
                AppError::injection(format!("could not start clipboard owner thread: {err}"))
            })?;
        match started_rx.recv() {
            Ok(Ok(hwnd_raw)) => Ok(Self {
                hwnd_raw,
                sender: Some(cmd_tx),
                thread: Some(thread),
            }),
            Ok(Err(err)) => {
                let _ = thread.join();
                Err(err)
            }
            Err(_) => {
                let _ = thread.join();
                Err(AppError::injection(
                    "the clipboard owner thread stopped before creating its window",
                ))
            }
        }
    }

    fn post_close(&mut self) {
        self.sender.take();
        let hwnd = self.hwnd_raw as HWND;
        unsafe {
            PostMessageW(hwnd, WM_CLOSE, 0, 0);
        }
    }
}

impl ClipboardWorkerHandle for ClipboardWorker {
    fn send(&self, command: ClipboardCommand) -> bool {
        let Some(sender) = &self.sender else {
            return false;
        };
        if sender.send(command).is_err() {
            return false;
        }
        let hwnd = self.hwnd_raw as HWND;
        // SAFETY: `hwnd` was created on the worker thread and remains valid until `WM_CLOSE`.
        unsafe { PostMessageW(hwnd, WM_CLIPBOARD_CMD, 0, 0) != 0 }
    }

    fn detach(mut self) {
        self.post_close();
        drop(self.thread.take());
    }
}

impl Drop for ClipboardWorker {
    fn drop(&mut self) {
        if let Some(thread) = self.thread.take() {
            self.post_close();
            let _ = thread.join();
        }
    }
}

fn run_owner_loop(
    retry: Arc<RetryConfig>,
    commands: mpsc::Receiver<ClipboardCommand>,
    started: mpsc::SyncSender<AppResult<usize>>,
) {
    let class_name = wide_null(&format!(
        "PlatformWindowsClipboardOwner_{}",
        NEXT_CLASS_ID.fetch_add(1, Ordering::Relaxed)
    ));
    // SAFETY: null retrieves the current executable's module handle.
    let instance: HINSTANCE = unsafe { GetModuleHandleW(null()) };
    let window_class = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        style: 0,
        lpfnWndProc: Some(owner_wnd_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: instance,
        hIcon: null_mut(),
        hCursor: null_mut(),
        hbrBackground: null_mut(),
        lpszMenuName: null(),
        lpszClassName: class_name.as_ptr(),
        hIconSm: null_mut(),
    };
    // SAFETY: `window_class` has valid size, callback, and NUL-terminated class name.
    if unsafe { RegisterClassExW(&window_class) } == 0 {
        let err = unsafe { GetLastError() };
        let _ = started.send(Err(AppError::injection(format!(
            "RegisterClassExW failed for clipboard owner window (error {err})"
        ))));
        return;
    }

    // SAFETY: `HWND_MESSAGE` creates a hidden message-only window capable of owning the clipboard
    let hwnd = unsafe {
        CreateWindowExW(
            0,
            class_name.as_ptr(),
            null(),
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            null_mut(),
            instance,
            null(),
        )
    };
    if hwnd.is_null() {
        let err = unsafe { GetLastError() };
        unsafe {
            UnregisterClassW(class_name.as_ptr(), instance);
        }
        let _ = started.send(Err(AppError::injection(format!(
            "CreateWindowExW failed for clipboard owner window (error {err})"
        ))));
        return;
    }

    let state_ptr = Box::into_raw(Box::new(OwnerState::new(hwnd, retry)));
    // SAFETY: `state_ptr` lives until after the message loop exits and the window is destroyed.
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);
    }

    let _ = started.send(Ok(hwnd as usize));

    // SAFETY: `MSG` is a plain C struct.
    let mut msg: MSG = unsafe { zeroed() };
    loop {
        let status = unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) };
        if status <= 0 {
            break;
        }
        if msg.hwnd == hwnd && msg.message == WM_CLIPBOARD_CMD {
            // SAFETY: `state_ptr` is owned by this thread for the entire loop.
            let state = unsafe { &*state_ptr };
            while let Ok(command) = commands.try_recv() {
                state.handle_command(command);
            }
        } else {
            unsafe {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
        drop(Box::from_raw(state_ptr));
        UnregisterClassW(class_name.as_ptr(), instance);
    }
}

unsafe extern "system" fn owner_wnd_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let result = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `GWLP_USERDATA` holds either 0 or the `OwnerState` pointer on this thread.
        let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const OwnerState;
        match message {
            WM_RENDERFORMAT => {
                if !ptr.is_null() {
                    unsafe { &*ptr }.handle_render_format(wparam as u32);
                }
                0
            }
            WM_RENDERALLFORMATS => {
                if !ptr.is_null() {
                    unsafe { &*ptr }.handle_render_all_formats();
                }
                0
            }
            WM_DESTROYCLIPBOARD => {
                if !ptr.is_null() {
                    unsafe { &*ptr }.handle_destroy_clipboard();
                }
                0
            }
            WM_CLOSE => {
                unsafe {
                    DestroyWindow(hwnd);
                }
                0
            }
            WM_DESTROY => {
                unsafe {
                    PostQuitMessage(0);
                }
                0
            }
            _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
        }
    }));
    result.unwrap_or_else(|_| unsafe { DefWindowProcW(hwnd, message, wparam, lparam) })
}
