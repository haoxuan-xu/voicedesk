//! Generic credentials stored in Windows Credential Manager, scoped by a caller-supplied service
//! name.
//!
//! Target names have the form `<service>:<key>`. If `service` contains `%` or `:`, those
//! characters are percent-escaped (`%25`, `%3A`) so distinct `(service, key)` pairs never collide
//! inside Windows Credential Manager's single `TargetName` keyspace. Windows Credential Manager
//! treats `TargetName` case-insensitively and limits generic credential blobs to 2560 bytes.

use std::borrow::Cow;

use dictation_api::SecretStore;
use dictation_types::{AppError, AppResult, SecretString};

/// Win32 `CRED_MAX_CREDENTIAL_BLOB_SIZE` (`5 * 512` bytes).
pub const MAX_CREDENTIAL_BLOB_BYTES: usize = 2560;

/// Win32 `CRED_MAX_GENERIC_TARGET_NAME_LENGTH` in UTF-16 code units.
pub const MAX_GENERIC_TARGET_NAME_UNITS: usize = 32767;

/// Win32 `ERROR_NOT_FOUND` returned by `CredReadW` and `CredDeleteW` when no credential matches.
pub const ERROR_NOT_FOUND_CODE: u32 = 1168;

fn validate_service(service: &str) -> AppResult<()> {
    if service.trim().is_empty() {
        return Err(AppError::validation(
            "credential service name must not be empty",
        ));
    }
    if service.contains('\0') {
        return Err(AppError::validation(
            "credential service name must not contain NUL characters",
        ));
    }
    Ok(())
}

fn validate_key(key: &str) -> AppResult<()> {
    if key.trim().is_empty() {
        return Err(AppError::validation("secret key must not be empty"));
    }
    if key.contains('\0') {
        return Err(AppError::validation(
            "secret key must not contain NUL characters",
        ));
    }
    Ok(())
}

fn escape_service(service: &str) -> Cow<'_, str> {
    if !service.contains(['%', ':']) {
        return Cow::Borrowed(service);
    }
    let mut escaped = String::with_capacity(service.len());
    for ch in service.chars() {
        match ch {
            '%' => escaped.push_str("%25"),
            ':' => escaped.push_str("%3A"),
            other => escaped.push(other),
        }
    }
    Cow::Owned(escaped)
}

/// Composes a `CRED_TYPE_GENERIC` target name from `service` and `key` as `<service>:<key>`,
/// escaping `%` and `:` inside `service` so `(service, key)` pairs stay unambiguous.
pub fn format_target_name(service: &str, key: &str) -> AppResult<String> {
    validate_service(service)?;
    validate_key(key)?;
    let target = format!("{}:{key}", escape_service(service));
    let utf16_units = target.encode_utf16().count();
    if utf16_units > MAX_GENERIC_TARGET_NAME_UNITS {
        return Err(AppError::validation(format!(
            "credential target name exceeds Windows limit of {MAX_GENERIC_TARGET_NAME_UNITS} UTF-16 code units ({utf16_units})"
        )));
    }
    Ok(target)
}

/// Validates that `bytes` fits within Windows Credential Manager's 2560-byte blob limit without
/// truncating.
pub fn validate_secret_bytes(bytes: &[u8]) -> AppResult<()> {
    if bytes.len() > MAX_CREDENTIAL_BLOB_BYTES {
        return Err(AppError::validation(format!(
            "secret exceeds Windows Credential Manager limit of {MAX_CREDENTIAL_BLOB_BYTES} bytes ({} bytes)",
            bytes.len()
        )));
    }
    Ok(())
}

/// Formats a Win32 credential manager error as [`dictation_types::ErrorKind::SecretStore`].
pub fn credential_error(operation: &str, code: u32) -> AppError {
    AppError::secret(format!(
        "Windows Credential Manager {operation} failed (error {code})"
    ))
}

/// Maps a Win32 error code from `CredReadW` to `Ok(None)` when absent or a secret-store error.
pub fn map_read_error(code: u32) -> AppResult<Option<Vec<u8>>> {
    if code == ERROR_NOT_FOUND_CODE {
        Ok(None)
    } else {
        Err(credential_error("read", code))
    }
}

/// Maps a Win32 error code from `CredDeleteW` to `Ok(false)` when absent or a secret-store error.
pub fn map_delete_error(code: u32) -> AppResult<bool> {
    if code == ERROR_NOT_FOUND_CODE {
        Ok(false)
    } else {
        Err(credential_error("delete", code))
    }
}

/// Low-level credential operations behind [`CredentialStore`], abstracted so validation and
/// target-name rules stay testable off Windows.
pub trait CredentialBackend: Send + Sync {
    fn read(&self, target: &str) -> AppResult<Option<Vec<u8>>>;
    fn write(&self, target: &str, blob: &[u8]) -> AppResult<()>;
    fn delete(&self, target: &str) -> AppResult<bool>;
}

/// [`SecretStore`] backed by Windows Credential Manager generic credentials under one service
/// name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CredentialStore<B> {
    service: String,
    backend: B,
}

impl<B> CredentialStore<B> {
    pub fn with_backend(service: impl Into<String>, backend: B) -> AppResult<Self> {
        let service = service.into();
        validate_service(&service)?;
        let min_target_units = escape_service(&service).encode_utf16().count() + 2;
        if min_target_units > MAX_GENERIC_TARGET_NAME_UNITS {
            return Err(AppError::validation(format!(
                "credential service name exceeds Windows target name limit of {MAX_GENERIC_TARGET_NAME_UNITS} UTF-16 code units"
            )));
        }
        Ok(Self { service, backend })
    }

    pub fn service(&self) -> &str {
        &self.service
    }
}

impl<B: CredentialBackend> SecretStore for CredentialStore<B> {
    fn get_secret(&self, key: &str) -> AppResult<Option<SecretString>> {
        let target = format_target_name(&self.service, key)?;
        let Some(bytes) = self.backend.read(&target)? else {
            return Ok(None);
        };
        let text = String::from_utf8(bytes).map_err(|_| {
            AppError::secret("Windows Credential Manager secret is not valid UTF-8")
        })?;
        Ok(Some(SecretString::new(text)))
    }

    fn set_secret(&self, key: &str, secret: SecretString) -> AppResult<()> {
        let target = format_target_name(&self.service, key)?;
        let bytes = secret.expose_secret().as_bytes();
        validate_secret_bytes(bytes)?;
        self.backend.write(&target, bytes)
    }

    fn delete_secret(&self, key: &str) -> AppResult<bool> {
        let target = format_target_name(&self.service, key)?;
        self.backend.delete(&target)
    }
}
