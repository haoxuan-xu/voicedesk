use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use dictation_api::SecretStore;
use dictation_types::{AppError, AppResult, ErrorKind, SecretString};
use platform_windows::{
    CredentialBackend, CredentialStore, ERROR_NOT_FOUND_CODE, MAX_CREDENTIAL_BLOB_BYTES,
    MAX_GENERIC_TARGET_NAME_UNITS, credential_error, format_target_name, map_delete_error,
    map_read_error, validate_secret_bytes,
};

#[derive(Debug, Default, Clone)]
struct FakeCredentialBackend {
    /// Stores entries under lowercase target names to match Windows Credential Manager's
    /// case-insensitive target matching.
    entries: Arc<Mutex<HashMap<String, Vec<u8>>>>,
    fail_with: Arc<Mutex<Option<AppError>>>,
}

impl FakeCredentialBackend {
    fn set_error(&self, err: Option<AppError>) {
        *self.fail_with.lock().unwrap() = err;
    }

    fn insert_raw(&self, target: &str, bytes: Vec<u8>) {
        self.entries
            .lock()
            .unwrap()
            .insert(target.to_lowercase(), bytes);
    }

    fn len(&self) -> usize {
        self.entries.lock().unwrap().len()
    }
}

impl CredentialBackend for FakeCredentialBackend {
    fn read(&self, target: &str) -> AppResult<Option<Vec<u8>>> {
        if let Some(err) = self.fail_with.lock().unwrap().clone() {
            return Err(err);
        }
        Ok(self
            .entries
            .lock()
            .unwrap()
            .get(&target.to_lowercase())
            .cloned())
    }

    fn write(&self, target: &str, blob: &[u8]) -> AppResult<()> {
        if let Some(err) = self.fail_with.lock().unwrap().clone() {
            return Err(err);
        }
        self.entries
            .lock()
            .unwrap()
            .insert(target.to_lowercase(), blob.to_vec());
        Ok(())
    }

    fn delete(&self, target: &str) -> AppResult<bool> {
        if let Some(err) = self.fail_with.lock().unwrap().clone() {
            return Err(err);
        }
        Ok(self
            .entries
            .lock()
            .unwrap()
            .remove(&target.to_lowercase())
            .is_some())
    }
}

#[test]
fn target_name_uses_service_colon_key_and_escapes_service_separators_unambiguously() {
    assert_eq!(
        format_target_name("com.voicedeck.desktop", "soniox.api_key").unwrap(),
        "com.voicedeck.desktop:soniox.api_key"
    );
    assert_eq!(
        format_target_name("voicedeck", "provider:region/slot").unwrap(),
        "voicedeck:provider:region/slot"
    );
    assert_eq!(
        format_target_name("urn:voicedeck", "api.key").unwrap(),
        "urn%3Avoicedeck:api.key"
    );
    assert_eq!(
        format_target_name("100%:app", "token").unwrap(),
        "100%25%3Aapp:token"
    );

    let pair_a = format_target_name("a:b", "c").unwrap();
    let pair_b = format_target_name("a", "b:c").unwrap();
    let pair_c = format_target_name("a%3Ab", "c").unwrap();
    assert_ne!(pair_a, pair_b);
    assert_ne!(pair_a, pair_c);
    assert_ne!(pair_b, pair_c);
}

#[test]
fn empty_whitespace_and_nul_service_or_key_are_rejected() {
    for bad in ["", "   ", "\t\n", "svc\0name", "\0"] {
        assert_eq!(
            CredentialStore::with_backend(bad, FakeCredentialBackend::default())
                .unwrap_err()
                .kind,
            ErrorKind::Validation,
            "service {bad:?}"
        );
        assert_eq!(
            format_target_name(bad, "valid.key").unwrap_err().kind,
            ErrorKind::Validation,
            "format service {bad:?}"
        );
    }

    let store =
        CredentialStore::with_backend("com.voicedeck.test", FakeCredentialBackend::default())
            .unwrap();
    for bad in ["", "   ", "\t\n", "key\0part", "\0"] {
        assert_eq!(
            store.get_secret(bad).unwrap_err().kind,
            ErrorKind::Validation,
            "get {bad:?}"
        );
        assert_eq!(
            store
                .set_secret(bad, SecretString::new("value"))
                .unwrap_err()
                .kind,
            ErrorKind::Validation,
            "set {bad:?}"
        );
        assert_eq!(
            store.delete_secret(bad).unwrap_err().kind,
            ErrorKind::Validation,
            "delete {bad:?}"
        );
    }
}

#[test]
fn target_name_enforces_utf16_code_unit_limit_including_surrogate_pairs() {
    let service = "svc";
    let max_ascii_key = "k".repeat(MAX_GENERIC_TARGET_NAME_UNITS - service.len() - 1);
    let exact = format_target_name(service, &max_ascii_key).unwrap();
    assert_eq!(exact.encode_utf16().count(), MAX_GENERIC_TARGET_NAME_UNITS);

    let too_long_ascii = format!("{max_ascii_key}x");
    assert_eq!(
        format_target_name(service, &too_long_ascii)
            .unwrap_err()
            .kind,
        ErrorKind::Validation
    );

    let mut surrogate_over = "k".repeat(MAX_GENERIC_TARGET_NAME_UNITS - service.len() - 2);
    surrogate_over.push('🔑');
    assert_eq!(
        format_target_name(service, &surrogate_over)
            .unwrap_err()
            .kind,
        ErrorKind::Validation
    );

    let huge_service = "s".repeat(MAX_GENERIC_TARGET_NAME_UNITS - 1);
    assert_eq!(
        CredentialStore::with_backend(huge_service, FakeCredentialBackend::default())
            .unwrap_err()
            .kind,
        ErrorKind::Validation
    );
}

#[test]
fn secret_blob_limit_allows_2560_bytes_and_rejects_larger_without_truncating_or_leaking() {
    assert_eq!(MAX_CREDENTIAL_BLOB_BYTES, 2560);
    assert!(validate_secret_bytes(&[]).is_ok());
    assert!(validate_secret_bytes(&vec![b'a'; 2559]).is_ok());
    assert!(validate_secret_bytes(&vec![b'a'; 2560]).is_ok());
    assert_eq!(
        validate_secret_bytes(&vec![b'a'; 2561]).unwrap_err().kind,
        ErrorKind::Validation
    );

    let backend = FakeCredentialBackend::default();
    let store = CredentialStore::with_backend("com.voicedeck.limit", backend.clone()).unwrap();

    let exact_secret = "x".repeat(MAX_CREDENTIAL_BLOB_BYTES);
    store
        .set_secret("exact.key", SecretString::new(exact_secret.clone()))
        .unwrap();
    assert_eq!(
        store.get_secret("exact.key").unwrap(),
        Some(SecretString::new(exact_secret))
    );

    let marker = "TOP_SECRET_MARKER_DO_NOT_LEAK";
    let mut oversize = format!("{marker}-");
    oversize.push_str(&"a".repeat(MAX_CREDENTIAL_BLOB_BYTES - oversize.len() - 1));
    oversize.push('é'); // 2 UTF-8 bytes -> 2561 total bytes
    assert_eq!(oversize.len(), MAX_CREDENTIAL_BLOB_BYTES + 1);

    let err = store
        .set_secret("oversize.key", SecretString::new(oversize))
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Validation);
    assert!(err.message.contains("2560"));
    assert!(err.message.contains("2561"));
    assert!(
        !err.message.contains(marker),
        "error message must never contain secret material"
    );
    assert_eq!(store.get_secret("oversize.key").unwrap(), None);
    assert_eq!(backend.len(), 1);
}

#[test]
fn win32_error_codes_map_not_found_and_secret_store_failures() {
    assert_eq!(map_read_error(ERROR_NOT_FOUND_CODE).unwrap(), None);
    assert!(!map_delete_error(ERROR_NOT_FOUND_CODE).unwrap());

    for code in [5_u32, 87, 1312] {
        let read_err = map_read_error(code).unwrap_err();
        assert_eq!(read_err.kind, ErrorKind::SecretStore);
        assert!(read_err.message.contains(&format!("error {code}")));

        let delete_err = map_delete_error(code).unwrap_err();
        assert_eq!(delete_err.kind, ErrorKind::SecretStore);
        assert!(delete_err.message.contains(&format!("error {code}")));

        let write_err = credential_error("write", code);
        assert_eq!(write_err.kind, ErrorKind::SecretStore);
        assert!(write_err.message.contains("write"));
        assert!(write_err.message.contains(&format!("error {code}")));
    }
}

#[test]
fn secret_store_roundtrip_overwrite_empty_isolation_and_trait_object() {
    let backend = FakeCredentialBackend::default();
    let store_a = CredentialStore::with_backend("svc.alpha", backend.clone()).unwrap();
    let store_b = CredentialStore::with_backend("svc.beta", backend.clone()).unwrap();
    assert_eq!(store_a.service(), "svc.alpha");

    let dyn_a: Box<dyn SecretStore> = Box::new(store_a.clone());

    assert_eq!(dyn_a.get_secret("missing.key").unwrap(), None);
    assert!(!dyn_a.has_secret("missing.key").unwrap());
    assert!(!dyn_a.delete_secret("missing.key").unwrap());

    dyn_a
        .set_secret("cloud.asr", SecretString::new("sk-Grüße-🔑"))
        .unwrap();
    store_b
        .set_secret("cloud.asr", SecretString::new("sk-beta"))
        .unwrap();

    assert_eq!(
        dyn_a.get_secret("cloud.asr").unwrap(),
        Some(SecretString::new("sk-Grüße-🔑"))
    );
    assert_eq!(
        store_b.get_secret("cloud.asr").unwrap(),
        Some(SecretString::new("sk-beta"))
    );
    assert!(dyn_a.has_secret("cloud.asr").unwrap());

    dyn_a
        .set_secret("cloud.asr", SecretString::new("sk-updated"))
        .unwrap();
    assert_eq!(
        dyn_a.get_secret("cloud.asr").unwrap(),
        Some(SecretString::new("sk-updated"))
    );

    dyn_a
        .set_secret("empty.key", SecretString::new(""))
        .unwrap();
    assert_eq!(
        dyn_a.get_secret("empty.key").unwrap(),
        Some(SecretString::new(""))
    );
    assert!(!dyn_a.has_secret("empty.key").unwrap());

    dyn_a
        .set_secret("empty.key", SecretString::new("   "))
        .unwrap();
    assert_eq!(
        dyn_a.get_secret("empty.key").unwrap(),
        Some(SecretString::new("   "))
    );
    assert!(!dyn_a.has_secret("empty.key").unwrap());

    assert!(dyn_a.delete_secret("cloud.asr").unwrap());
    assert!(!dyn_a.delete_secret("cloud.asr").unwrap());
    assert_eq!(dyn_a.get_secret("cloud.asr").unwrap(), None);
    assert_eq!(
        store_b.get_secret("cloud.asr").unwrap(),
        Some(SecretString::new("sk-beta"))
    );

    let colon_svc = CredentialStore::with_backend("a:b", backend.clone()).unwrap();
    let plain_svc = CredentialStore::with_backend("a", backend.clone()).unwrap();
    colon_svc
        .set_secret("c", SecretString::new("from-a-colon-b"))
        .unwrap();
    plain_svc
        .set_secret("b:c", SecretString::new("from-a"))
        .unwrap();
    assert_eq!(
        colon_svc.get_secret("c").unwrap(),
        Some(SecretString::new("from-a-colon-b"))
    );
    assert_eq!(
        plain_svc.get_secret("b:c").unwrap(),
        Some(SecretString::new("from-a"))
    );
}

#[test]
fn invalid_utf8_and_backend_errors_return_secret_store_error() {
    let backend = FakeCredentialBackend::default();
    let store = CredentialStore::with_backend("com.voicedeck.utf8", backend.clone()).unwrap();
    let target = format_target_name("com.voicedeck.utf8", "corrupt.key").unwrap();
    backend.insert_raw(&target, vec![0xFF, 0xFE, 0xFD]);

    assert_eq!(
        store.get_secret("corrupt.key").unwrap_err().kind,
        ErrorKind::SecretStore
    );

    backend.set_error(Some(credential_error("read", 1312)));
    assert_eq!(
        store.get_secret("any.key").unwrap_err().kind,
        ErrorKind::SecretStore
    );
    assert_eq!(
        store.has_secret("any.key").unwrap_err().kind,
        ErrorKind::SecretStore
    );
}
