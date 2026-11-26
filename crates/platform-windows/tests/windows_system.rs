//! Integration tests running against real Windows APIs without opening UI windows or touching
//! user credentials outside freshly generated random test service names.

#![cfg(target_os = "windows")]

use std::cell::RefCell;
use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use dictation_api::{PermissionProvider, SecretStore};
use dictation_types::{ErrorKind, PermissionKind, SecretString};
use platform_windows::{MAX_CREDENTIAL_BLOB_BYTES, WindowsPermissions, WindowsSecretStore};

struct ScratchCredentials {
    store: WindowsSecretStore,
    tracked_keys: RefCell<Vec<String>>,
}

fn unique_service(test: &str) -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let nonce = RandomState::new().hash_one((pid, seq, nanos));
    format!("platform-windows-test-{test}-{pid}-{nonce:016x}")
}

impl ScratchCredentials {
    fn new(test: &str) -> Self {
        Self::with_service(unique_service(test))
    }

    fn with_service(service: String) -> Self {
        let store = WindowsSecretStore::new(service).expect("unique test service name is valid");
        Self {
            store,
            tracked_keys: RefCell::new(Vec::new()),
        }
    }

    fn track(&self, key: &str) {
        self.tracked_keys.borrow_mut().push(key.to_owned());
    }

    fn set(&self, key: &str, value: &str) {
        self.track(key);
        self.store
            .set_secret(key, SecretString::new(value))
            .expect("write secret");
    }
}

impl Drop for ScratchCredentials {
    fn drop(&mut self) {
        for key in self.tracked_keys.get_mut().iter() {
            let _ = self.store.delete_secret(key);
        }
    }
}

#[test]
fn permissions_report_lists_only_microphone_and_rejects_other_kinds() {
    let report = WindowsPermissions.permissions().unwrap();
    let kinds: Vec<PermissionKind> = report.permissions.iter().map(|(kind, _)| *kind).collect();
    assert_eq!(kinds, [PermissionKind::Microphone]);

    assert_eq!(
        WindowsPermissions
            .request(PermissionKind::Microphone)
            .unwrap_err()
            .kind,
        ErrorKind::Unsupported
    );

    for kind in [
        PermissionKind::Accessibility,
        PermissionKind::InputMonitoring,
        PermissionKind::SystemAudio,
        PermissionKind::PortalGlobalShortcuts,
        PermissionKind::PortalRemoteInput,
    ] {
        assert_eq!(
            WindowsPermissions.request(kind).unwrap_err().kind,
            ErrorKind::Validation
        );
        assert_eq!(
            WindowsPermissions.open_settings(kind).unwrap_err().kind,
            ErrorKind::Validation
        );
    }
}

#[test]
fn credential_manager_roundtrip_overwrite_empty_limit_and_isolation() {
    let first = ScratchCredentials::new("roundtrip-a");
    let second = ScratchCredentials::new("roundtrip-b");
    let store: Box<dyn SecretStore> = Box::new(first.store.clone());

    assert_eq!(store.get_secret("missing.key").unwrap(), None);
    assert!(!store.has_secret("missing.key").unwrap());
    assert!(!store.delete_secret("missing.key").unwrap());

    first.set("cloud.asr.key", "sk-first-Grüße-🔑");
    second.set("cloud.asr.key", "sk-second");
    assert_eq!(
        store.get_secret("cloud.asr.key").unwrap(),
        Some(SecretString::new("sk-first-Grüße-🔑"))
    );
    assert!(store.has_secret("cloud.asr.key").unwrap());

    first.set("cloud.asr.key", "sk-updated");
    assert_eq!(
        store.get_secret("cloud.asr.key").unwrap(),
        Some(SecretString::new("sk-updated"))
    );
    assert_eq!(
        second.store.get_secret("cloud.asr.key").unwrap(),
        Some(SecretString::new("sk-second"))
    );

    first.set("empty.token", "");
    assert_eq!(
        store.get_secret("empty.token").unwrap(),
        Some(SecretString::new(""))
    );
    assert!(!store.has_secret("empty.token").unwrap());

    let exact = "a".repeat(MAX_CREDENTIAL_BLOB_BYTES);
    first.set("max.token", &exact);
    assert_eq!(
        store.get_secret("max.token").unwrap(),
        Some(SecretString::new(exact))
    );
    assert_eq!(
        store
            .set_secret(
                "over.token",
                SecretString::new("a".repeat(MAX_CREDENTIAL_BLOB_BYTES + 1)),
            )
            .unwrap_err()
            .kind,
        ErrorKind::Validation
    );
    assert_eq!(store.get_secret("over.token").unwrap(), None);

    assert!(store.delete_secret("cloud.asr.key").unwrap());
    assert!(!store.delete_secret("cloud.asr.key").unwrap());
    assert_eq!(store.get_secret("cloud.asr.key").unwrap(), None);
    assert_eq!(
        second.store.get_secret("cloud.asr.key").unwrap(),
        Some(SecretString::new("sk-second"))
    );
}
