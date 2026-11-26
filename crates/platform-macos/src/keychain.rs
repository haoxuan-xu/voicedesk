//! Generic-password entries in the macOS login keychain, scoped to a caller-supplied service name.

use std::ffi::c_void;
use std::ptr::{self, NonNull};

use dictation_api::SecretStore;
use dictation_types::{AppError, AppResult, SecretString};
use objc2_core_foundation::{CFBoolean, CFData, CFDictionary, CFRetained, CFString, CFType};

const ERR_SEC_SUCCESS: i32 = 0;
const ERR_SEC_DUPLICATE_ITEM: i32 = -25299;
const ERR_SEC_ITEM_NOT_FOUND: i32 = -25300;

#[link(name = "Security", kind = "framework")]
unsafe extern "C" {
    static kSecClass: &'static CFString;
    static kSecClassGenericPassword: &'static CFString;
    static kSecAttrService: &'static CFString;
    static kSecAttrAccount: &'static CFString;
    static kSecValueData: &'static CFString;
    static kSecReturnData: &'static CFString;
    static kSecMatchLimit: &'static CFString;
    static kSecMatchLimitOne: &'static CFString;

    fn SecItemAdd(attributes: &CFDictionary, result: *mut *const CFType) -> i32;
    fn SecItemCopyMatching(query: &CFDictionary, result: *mut *const CFType) -> i32;
    fn SecItemUpdate(query: &CFDictionary, attributes_to_update: &CFDictionary) -> i32;
    fn SecItemDelete(query: &CFDictionary) -> i32;
    fn SecCopyErrorMessageString(status: i32, reserved: *mut c_void) -> *const CFString;
}

/// Credentials stored as generic-password entries under one keychain service name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MacosSecretStore {
    service: String,
}

impl MacosSecretStore {
    pub fn new(service: impl Into<String>) -> AppResult<Self> {
        let service = service.into();
        if service.trim().is_empty() {
            return Err(AppError::validation(
                "keychain service name must not be empty",
            ));
        }
        Ok(Self { service })
    }

    pub fn service(&self) -> &str {
        &self.service
    }
}

impl SecretStore for MacosSecretStore {
    fn get_secret(&self, key: &str) -> AppResult<Option<SecretString>> {
        validate_key(key)?;
        let service = CFString::from_str(&self.service);
        let account = CFString::from_str(key);
        // SAFETY: constant string keys defined by the system Security framework.
        let query = unsafe {
            cf_dict(&[
                (kSecClass, kSecClassGenericPassword.as_ref()),
                (kSecAttrService, service.as_ref()),
                (kSecAttrAccount, account.as_ref()),
                (kSecReturnData, CFBoolean::new(true).as_ref()),
                (kSecMatchLimit, kSecMatchLimitOne.as_ref()),
            ])
        };

        let mut raw: *const CFType = ptr::null();
        // SAFETY: `query` is a valid dictionary; on success, `raw` receives a retained CF object.
        let status = unsafe { SecItemCopyMatching(query.as_opaque(), &mut raw) };
        match status {
            ERR_SEC_ITEM_NOT_FOUND => return Ok(None),
            ERR_SEC_SUCCESS => {}
            other => return Err(keychain_error("read", other)),
        }

        let ptr = NonNull::new(raw.cast_mut())
            .ok_or_else(|| AppError::secret("keychain read returned no data"))?;
        // SAFETY: `SecItemCopyMatching` follows the create rule and returned a non-null CF object.
        let value: CFRetained<CFType> = unsafe { CFRetained::from_raw(ptr) };
        let data = value
            .downcast::<CFData>()
            .map_err(|_| AppError::secret("keychain read returned unexpected type"))?;
        let text = String::from_utf8(data.to_vec())
            .map_err(|_| AppError::secret("keychain secret is not valid UTF-8"))?;
        Ok(Some(SecretString::new(text)))
    }

    fn set_secret(&self, key: &str, secret: SecretString) -> AppResult<()> {
        validate_key(key)?;
        let service = CFString::from_str(&self.service);
        let account = CFString::from_str(key);
        let data = CFData::from_bytes(secret.expose_secret().as_bytes());
        // SAFETY: constant string keys defined by the system Security framework.
        let attributes = unsafe {
            cf_dict(&[
                (kSecClass, kSecClassGenericPassword.as_ref()),
                (kSecAttrService, service.as_ref()),
                (kSecAttrAccount, account.as_ref()),
                (kSecValueData, data.as_ref()),
            ])
        };

        // SAFETY: `attributes` is a valid dictionary; a null out pointer discards the added ref.
        let status = unsafe { SecItemAdd(attributes.as_opaque(), ptr::null_mut()) };
        match status {
            ERR_SEC_SUCCESS => Ok(()),
            ERR_SEC_DUPLICATE_ITEM => {
                // SAFETY: constant string keys defined by the system Security framework.
                let query = unsafe {
                    cf_dict(&[
                        (kSecClass, kSecClassGenericPassword.as_ref()),
                        (kSecAttrService, service.as_ref()),
                        (kSecAttrAccount, account.as_ref()),
                    ])
                };
                // SAFETY: constant string key defined by the system Security framework.
                let update = unsafe { cf_dict(&[(kSecValueData, data.as_ref())]) };
                // SAFETY: both dictionaries are valid for the duration of the call.
                let update_status = unsafe { SecItemUpdate(query.as_opaque(), update.as_opaque()) };
                if update_status == ERR_SEC_SUCCESS {
                    Ok(())
                } else {
                    Err(keychain_error("update", update_status))
                }
            }
            other => Err(keychain_error("write", other)),
        }
    }

    fn delete_secret(&self, key: &str) -> AppResult<bool> {
        validate_key(key)?;
        let service = CFString::from_str(&self.service);
        let account = CFString::from_str(key);
        // SAFETY: constant string keys defined by the system Security framework.
        let query = unsafe {
            cf_dict(&[
                (kSecClass, kSecClassGenericPassword.as_ref()),
                (kSecAttrService, service.as_ref()),
                (kSecAttrAccount, account.as_ref()),
            ])
        };

        // SAFETY: `query` is a valid dictionary for the duration of the call.
        let status = unsafe { SecItemDelete(query.as_opaque()) };
        match status {
            ERR_SEC_SUCCESS => Ok(true),
            ERR_SEC_ITEM_NOT_FOUND => Ok(false),
            other => Err(keychain_error("delete", other)),
        }
    }
}

fn validate_key(key: &str) -> AppResult<()> {
    if key.trim().is_empty() {
        return Err(AppError::validation("secret key must not be empty"));
    }
    Ok(())
}

fn cf_dict(entries: &[(&CFString, &CFType)]) -> CFRetained<CFDictionary<CFString, CFType>> {
    let keys: Vec<&CFString> = entries.iter().map(|(key, _)| *key).collect();
    let values: Vec<&CFType> = entries.iter().map(|(_, value)| *value).collect();
    CFDictionary::from_slices(&keys, &values)
}

fn keychain_error(operation: &str, status: i32) -> AppError {
    // SAFETY: takes an OSStatus and null reserved pointer; returns an owned CFString or null.
    let raw = unsafe { SecCopyErrorMessageString(status, ptr::null_mut()) };
    let detail = NonNull::new(raw.cast_mut()).map(|ptr| {
        // SAFETY: `SecCopyErrorMessageString` follows the create rule when non-null.
        let message: CFRetained<CFString> = unsafe { CFRetained::from_raw(ptr) };
        message.to_string()
    });
    match detail {
        Some(detail) if !detail.is_empty() => AppError::secret(format!(
            "keychain {operation} failed (OSStatus {status}): {detail}"
        )),
        _ => AppError::secret(format!("keychain {operation} failed (OSStatus {status})")),
    }
}

#[cfg(test)]
mod tests {
    use dictation_types::ErrorKind;

    use super::*;

    #[test]
    fn system_status_maps_to_secret_store_error_with_status_code() {
        let err = keychain_error("read", ERR_SEC_ITEM_NOT_FOUND);
        assert_eq!(err.kind, ErrorKind::SecretStore);
        assert!(
            err.message
                .starts_with("keychain read failed (OSStatus -25300): ")
        );

        let unknown = keychain_error("write", -1);
        assert_eq!(unknown.kind, ErrorKind::SecretStore);
        assert!(
            unknown
                .message
                .contains("keychain write failed (OSStatus -1)")
        );
    }
}
