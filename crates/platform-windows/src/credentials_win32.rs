//! Win32 `CredReadW` / `CredWriteW` / `CredDeleteW` backend for [`crate::CredentialStore`].

use std::ptr::null_mut;
use std::slice;

use dictation_types::{AppError, AppResult};
use windows_sys::Win32::Foundation::{ERROR_NOT_FOUND, GetLastError};
use windows_sys::Win32::Security::Credentials::{
    CRED_MAX_CREDENTIAL_BLOB_SIZE, CRED_MAX_GENERIC_TARGET_NAME_LENGTH, CRED_PERSIST_LOCAL_MACHINE,
    CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree, CredReadW, CredWriteW,
};

use crate::credentials::{
    CredentialBackend, ERROR_NOT_FOUND_CODE, MAX_CREDENTIAL_BLOB_BYTES,
    MAX_GENERIC_TARGET_NAME_UNITS, credential_error, map_delete_error, map_read_error,
    validate_secret_bytes,
};

const _: () = {
    assert!(MAX_CREDENTIAL_BLOB_BYTES == CRED_MAX_CREDENTIAL_BLOB_SIZE as usize);
    assert!(MAX_GENERIC_TARGET_NAME_UNITS == CRED_MAX_GENERIC_TARGET_NAME_LENGTH as usize);
    assert!(ERROR_NOT_FOUND_CODE == ERROR_NOT_FOUND);
};

fn wide_null(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

struct CredGuard(*mut CREDENTIALW);

impl Drop for CredGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` was allocated by a successful `CredReadW` call.
            unsafe {
                CredFree(self.0.cast());
            }
        }
    }
}

/// Real Windows Credential Manager backend using `CRED_TYPE_GENERIC` and
/// `CRED_PERSIST_LOCAL_MACHINE`.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SystemCredentialBackend;

impl CredentialBackend for SystemCredentialBackend {
    fn read(&self, target: &str) -> AppResult<Option<Vec<u8>>> {
        let wide_target = wide_null(target);
        let mut raw: *mut CREDENTIALW = null_mut();
        // SAFETY: `wide_target` is NUL-terminated UTF-16; on success `raw` holds a buffer owned by
        let ok = unsafe { CredReadW(wide_target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut raw) };
        if ok == 0 {
            let err = unsafe { GetLastError() };
            return map_read_error(err);
        }
        if raw.is_null() {
            return Err(AppError::secret(
                "Windows Credential Manager read returned a null credential",
            ));
        }
        let guard = CredGuard(raw);
        // SAFETY: `guard.0` is non-null and stays valid until `guard` drops.
        let cred = unsafe { &*guard.0 };
        let len = cred.CredentialBlobSize as usize;
        if len == 0 {
            return Ok(Some(Vec::new()));
        }
        if cred.CredentialBlob.is_null() {
            return Err(AppError::secret(
                "Windows Credential Manager read returned a null blob with non-zero length",
            ));
        }
        // SAFETY: `CredentialBlob` points into the single buffer returned by `CredReadW` and has
        let bytes = unsafe { slice::from_raw_parts(cred.CredentialBlob, len) };
        Ok(Some(bytes.to_vec()))
    }

    fn write(&self, target: &str, blob: &[u8]) -> AppResult<()> {
        validate_secret_bytes(blob)?;
        let mut wide_target = wide_null(target);
        let mut blob_buf = blob.to_vec();
        let blob_size = u32::try_from(blob_buf.len()).map_err(|_| {
            AppError::validation(format!(
                "secret exceeds Windows Credential Manager limit of {MAX_CREDENTIAL_BLOB_BYTES} bytes ({} bytes)",
                blob_buf.len()
            ))
        })?;
        let blob_ptr = if blob_buf.is_empty() {
            null_mut()
        } else {
            blob_buf.as_mut_ptr()
        };
        let credential = CREDENTIALW {
            Flags: 0,
            Type: CRED_TYPE_GENERIC,
            TargetName: wide_target.as_mut_ptr(),
            CredentialBlobSize: blob_size,
            CredentialBlob: blob_ptr,
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            ..CREDENTIALW::default()
        };
        // SAFETY: `wide_target` and `blob_buf` remain live and valid for the duration of the call.
        let ok = unsafe { CredWriteW(&credential, 0) };
        if ok == 0 {
            let err = unsafe { GetLastError() };
            return Err(credential_error("write", err));
        }
        Ok(())
    }

    fn delete(&self, target: &str) -> AppResult<bool> {
        let wide_target = wide_null(target);
        // SAFETY: `wide_target` is NUL-terminated UTF-16.
        let ok = unsafe { CredDeleteW(wide_target.as_ptr(), CRED_TYPE_GENERIC, 0) };
        if ok == 0 {
            let err = unsafe { GetLastError() };
            return map_delete_error(err);
        }
        Ok(true)
    }
}
