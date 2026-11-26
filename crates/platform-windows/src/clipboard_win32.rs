//! Low-level Win32 clipboard primitives: retrying `OpenClipboard` guard, safe `HGLOBAL` byte
//! transfers, delayed-rendering declaration, and Windows clipboard-history exclusion markers.

use std::ptr::{copy_nonoverlapping, null_mut};
use std::slice;
use std::thread;
use std::time::Duration;

use dictation_types::{AppError, AppResult};
use windows_sys::Win32::Foundation::{
    ERROR_SUCCESS, GetLastError, GlobalFree, HANDLE, HGLOBAL, HWND, SetLastError,
};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EnumClipboardFormats, GetClipboardData, GetClipboardFormatNameW, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{
    GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock,
};

use crate::clipboard_contents::{
    ClipboardEntry, ClipboardFormat, ClipboardSnapshot, FORMAT_CAN_INCLUDE_HISTORY,
    FORMAT_CAN_UPLOAD_CLOUD, FORMAT_EXCLUDE_MONITOR, ObservedFormat, is_registered_format_id,
    should_read_format,
};
use crate::clipboard_formats_data::cf;

/// Maximum UTF-16 length of a Windows atom / registered clipboard format name, including the
/// terminating NUL.
const MAX_FORMAT_NAME_UNITS: usize = 256;

pub(crate) fn wide_null(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Holds the Windows clipboard open and closes it automatically on drop.
pub(crate) struct ClipboardLock;

impl ClipboardLock {
    /// Opens the clipboard associated with `owner`, retrying up to `attempts` times when another
    /// window briefly holds the clipboard lock.
    pub(crate) fn open(owner: HWND, attempts: u32, retry_interval_ms: u64) -> AppResult<Self> {
        let total = attempts.max(1);
        let pause = Duration::from_millis(retry_interval_ms);
        let mut last_error = ERROR_SUCCESS;
        for attempt in 0..total {
            // SAFETY: `owner` is the valid message-only window owned by this thread.
            if unsafe { OpenClipboard(owner) } != 0 {
                return Ok(Self);
            }
            last_error = unsafe { GetLastError() };
            if attempt + 1 < total && !pause.is_zero() {
                thread::sleep(pause);
            }
        }
        Err(AppError::injection(format!(
            "could not open the Windows clipboard after {total} attempt(s) (error {last_error})"
        )))
    }
}

impl Drop for ClipboardLock {
    fn drop(&mut self) {
        // SAFETY: only constructed after a matching successful `OpenClipboard`.
        unsafe {
            CloseClipboard();
        }
    }
}

struct GlobalLockGuard(HGLOBAL);

impl Drop for GlobalLockGuard {
    fn drop(&mut self) {
        // SAFETY: constructed only after a non-null `GlobalLock` on `self.0`.
        unsafe {
            GlobalUnlock(self.0);
        }
    }
}

/// Copies the raw bytes of an `HGLOBAL` handle returned by `GetClipboardData`. Never frees the
/// handle because the clipboard owns it.
pub(crate) fn read_hglobal_bytes(handle: HANDLE) -> Option<Vec<u8>> {
    if handle.is_null() {
        return None;
    }
    // SAFETY: caller holds the clipboard open and only passes handles for verified `HGLOBAL`
    unsafe { SetLastError(ERROR_SUCCESS) };
    let size = unsafe { GlobalSize(handle) };
    if size == 0 {
        let err = unsafe { GetLastError() };
        return (err == ERROR_SUCCESS).then(Vec::new);
    }
    let ptr = unsafe { GlobalLock(handle) };
    if ptr.is_null() {
        return None;
    }
    let _unlock = GlobalLockGuard(handle);
    let mut bytes = Vec::new();
    if bytes.try_reserve_exact(size).is_err() {
        return None;
    }
    // SAFETY: `ptr` is locked for `size` readable bytes until `_unlock` drops.
    let slice = unsafe { slice::from_raw_parts(ptr.cast::<u8>(), size) };
    bytes.extend_from_slice(slice);
    Some(bytes)
}

/// Allocates a `GMEM_MOVEABLE` buffer containing `bytes` and hands ownership to the clipboard
/// via `SetClipboardData`. Frees the buffer if `SetClipboardData` fails.
pub(crate) fn set_clipboard_bytes(format_id: u32, bytes: &[u8]) -> AppResult<()> {
    // SAFETY: `GMEM_MOVEABLE` is required by Windows for clipboard memory objects.
    let hmem = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes.len()) };
    if hmem.is_null() {
        let err = unsafe { GetLastError() };
        return Err(AppError::injection(format!(
            "could not allocate clipboard memory (error {err})"
        )));
    }
    if !bytes.is_empty() {
        let ptr = unsafe { GlobalLock(hmem) };
        if ptr.is_null() {
            let err = unsafe { GetLastError() };
            unsafe {
                GlobalFree(hmem);
            }
            return Err(AppError::injection(format!(
                "could not lock clipboard memory (error {err})"
            )));
        }
        // SAFETY: `hmem` was allocated with `bytes.len()` writable bytes.
        unsafe {
            copy_nonoverlapping(bytes.as_ptr(), ptr.cast::<u8>(), bytes.len());
            GlobalUnlock(hmem);
        }
    }
    // SAFETY: caller either holds the clipboard open as owner or is inside `WM_RENDERFORMAT`.
    let assigned = unsafe { SetClipboardData(format_id, hmem) };
    if assigned.is_null() {
        let err = unsafe { GetLastError() };
        unsafe {
            GlobalFree(hmem);
        }
        return Err(AppError::injection(format!(
            "SetClipboardData failed for format {format_id} (error {err})"
        )));
    }
    Ok(())
}

/// Declares delayed rendering for `format_id` by passing a null handle to `SetClipboardData`.
/// Because `SetClipboardData` returns the passed handle (`NULL`) on success as well as failure,
/// `GetLastError` must be cleared beforehand and checked afterwards.
pub(crate) fn set_clipboard_delayed(format_id: u32) -> AppResult<()> {
    // SAFETY: clearing thread-local last error before calling `SetClipboardData`.
    unsafe {
        SetLastError(ERROR_SUCCESS);
    }
    let assigned = unsafe { SetClipboardData(format_id, null_mut()) };
    if assigned.is_null() {
        let err = unsafe { GetLastError() };
        if err != ERROR_SUCCESS {
            return Err(AppError::injection(format!(
                "SetClipboardData delayed rendering failed for format {format_id} (error {err})"
            )));
        }
    }
    Ok(())
}

fn register_format(name: &str) -> u32 {
    let wide = wide_null(name);
    // SAFETY: `wide` is NUL-terminated UTF-16.
    unsafe { RegisterClipboardFormatW(wide.as_ptr()) }
}

fn read_format_name(format_id: u32) -> Option<String> {
    let mut buf = [0_u16; MAX_FORMAT_NAME_UNITS];
    // SAFETY: `buf` is valid writable memory of `MAX_FORMAT_NAME_UNITS` UTF-16 units.
    let len = unsafe { GetClipboardFormatNameW(format_id, buf.as_mut_ptr(), buf.len() as i32) };
    if len <= 0 {
        return None;
    }
    Some(String::from_utf16_lossy(&buf[..len as usize]))
}

/// Cached registered clipboard format IDs for Windows clipboard history and cloud sync control.
#[derive(Debug, Clone, Copy)]
pub(crate) struct RegisteredFormats {
    exclude_monitor: u32,
    can_include_history: u32,
    can_upload_cloud: u32,
}

impl RegisteredFormats {
    pub(crate) fn register() -> Self {
        Self {
            exclude_monitor: register_format(FORMAT_EXCLUDE_MONITOR),
            can_include_history: register_format(FORMAT_CAN_INCLUDE_HISTORY),
            can_upload_cloud: register_format(FORMAT_CAN_UPLOAD_CLOUD),
        }
    }

    /// Marks transient paste text as excluded from clipboard history, cloud sync, and monitors.
    /// Written eagerly with real `HGLOBAL` handles so monitors never trigger `WM_RENDERFORMAT`.
    pub(crate) fn write_transient_markers(&self) {
        if self.exclude_monitor != 0 {
            let _ = set_clipboard_bytes(self.exclude_monitor, &1_u32.to_le_bytes());
        }
        self.write_history_exclusion();
    }

    /// Prevents restored clipboard contents from creating duplicate clipboard-history or cloud
    /// entries while still allowing normal clipboard readers to inspect them.
    pub(crate) fn write_history_exclusion(&self) {
        let zero = 0_u32.to_le_bytes();
        if self.can_include_history != 0 {
            let _ = set_clipboard_bytes(self.can_include_history, &zero);
        }
        if self.can_upload_cloud != 0 {
            let _ = set_clipboard_bytes(self.can_upload_cloud, &zero);
        }
    }
}

/// Enumerates and copies all safe restorable formats from the currently open clipboard.
pub(crate) fn read_snapshot() -> AppResult<ClipboardSnapshot> {
    let mut ids = Vec::new();
    let mut current = 0_u32;
    loop {
        // SAFETY: caller holds the clipboard open.
        unsafe { SetLastError(ERROR_SUCCESS) };
        current = unsafe { EnumClipboardFormats(current) };
        if current == 0 {
            let err = unsafe { GetLastError() };
            if err != ERROR_SUCCESS {
                return Err(AppError::injection(format!(
                    "EnumClipboardFormats failed (error {err})"
                )));
            }
            break;
        }
        ids.push(current);
    }

    let has_unicode_text = ids.contains(&cf::UNICODETEXT);
    let has_dib = ids.iter().any(|id| matches!(*id, cf::DIB | cf::DIBV5));

    let mut observed = Vec::with_capacity(ids.len());
    for id in ids {
        let format = if is_registered_format_id(id) {
            match read_format_name(id) {
                Some(name) => ClipboardFormat::Registered(name),
                None => ClipboardFormat::Standard(id),
            }
        } else {
            ClipboardFormat::Standard(id)
        };
        let data = if should_read_format(&format, has_unicode_text, has_dib) {
            // SAFETY: caller holds the clipboard open and `should_read_format` filters out
            let handle = unsafe { GetClipboardData(id) };
            read_hglobal_bytes(handle)
        } else {
            None
        };
        observed.push(ObservedFormat { format, data });
    }

    Ok(ClipboardSnapshot::from_read(observed))
}

/// Writes every saved entry back to the currently open, emptied clipboard.
pub(crate) fn write_entries(entries: &[ClipboardEntry]) -> AppResult<()> {
    for entry in entries {
        let format_id = match &entry.format {
            ClipboardFormat::Standard(id) => *id,
            ClipboardFormat::Registered(name) => {
                let id = register_format(name);
                if id == 0 {
                    let err = unsafe { GetLastError() };
                    return Err(AppError::injection(format!(
                        "RegisterClipboardFormatW failed for {name:?} (error {err})"
                    )));
                }
                id
            }
        };
        set_clipboard_bytes(format_id, &entry.data)?;
    }
    Ok(())
}
