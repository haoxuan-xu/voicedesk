//! Integration tests for macOS keychain secret storage.
//! Only touches entries under freshly generated random service names and deletes them on drop.

#![cfg(target_os = "macos")]

use std::cell::RefCell;
use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use dictation_api::SecretStore;
use dictation_types::{ErrorKind, SecretString};
use platform_macos::MacosSecretStore;

struct ScratchKeychain {
    store: MacosSecretStore,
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
    format!("platform-macos-test-{test}-{pid}-{nonce:016x}")
}

impl ScratchKeychain {
    fn new(test: &str) -> Self {
        Self::with_service(unique_service(test))
    }

    fn with_service(service: String) -> Self {
        let store = MacosSecretStore::new(service).expect("unique test service name is valid");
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

impl Drop for ScratchKeychain {
    fn drop(&mut self) {
        for key in self.tracked_keys.get_mut().iter() {
            let _ = self.store.delete_secret(key);
        }
    }
}

#[test]
fn empty_service_and_empty_key_are_rejected() {
    assert_eq!(
        MacosSecretStore::new("").unwrap_err().kind,
        ErrorKind::Validation
    );
    assert_eq!(
        MacosSecretStore::new("   ").unwrap_err().kind,
        ErrorKind::Validation
    );

    let scratch = ScratchKeychain::new("validation");
    assert_eq!(
        scratch.store.get_secret("").unwrap_err().kind,
        ErrorKind::Validation
    );
    assert_eq!(
        scratch
            .store
            .set_secret("  ", SecretString::new("value"))
            .unwrap_err()
            .kind,
        ErrorKind::Validation
    );
    assert_eq!(
        scratch.store.delete_secret("").unwrap_err().kind,
        ErrorKind::Validation
    );
}

#[test]
fn write_read_overwrite_delete_and_missing_read_roundtrip() {
    let scratch = ScratchKeychain::new("roundtrip");
    let store = &scratch.store;

    assert_eq!(store.get_secret("missing.key").unwrap(), None);
    assert!(!store.has_secret("missing.key").unwrap());
    assert!(!store.delete_secret("missing.key").unwrap());

    scratch.set("cloud.asr.key", "sk-first-Grüße-🔑");
    scratch.set("cloud.llm.key", "sk-llm-initial");

    assert_eq!(
        store.get_secret("cloud.asr.key").unwrap(),
        Some(SecretString::new("sk-first-Grüße-🔑"))
    );
    assert_eq!(
        store.get_secret("cloud.llm.key").unwrap(),
        Some(SecretString::new("sk-llm-initial"))
    );
    assert!(store.has_secret("cloud.asr.key").unwrap());

    scratch.set("cloud.asr.key", "sk-updated-value");
    assert_eq!(
        store.get_secret("cloud.asr.key").unwrap(),
        Some(SecretString::new("sk-updated-value"))
    );
    assert_eq!(
        store.get_secret("cloud.llm.key").unwrap(),
        Some(SecretString::new("sk-llm-initial"))
    );

    assert!(store.delete_secret("cloud.asr.key").unwrap());
    assert!(!store.delete_secret("cloud.asr.key").unwrap());
    assert_eq!(store.get_secret("cloud.asr.key").unwrap(), None);
    assert!(!store.has_secret("cloud.asr.key").unwrap());
    assert_eq!(
        store.get_secret("cloud.llm.key").unwrap(),
        Some(SecretString::new("sk-llm-initial"))
    );

    assert!(store.delete_secret("cloud.llm.key").unwrap());
    assert_eq!(store.get_secret("cloud.llm.key").unwrap(), None);
}

#[test]
fn empty_secret_roundtrips_and_does_not_count_as_having_a_secret() {
    let scratch = ScratchKeychain::new("empty-value");
    scratch.set("empty.token", "");

    assert_eq!(
        scratch.store.get_secret("empty.token").unwrap(),
        Some(SecretString::new(""))
    );
    assert!(!scratch.store.has_secret("empty.token").unwrap());

    scratch.set("empty.token", "non-empty");
    assert!(scratch.store.has_secret("empty.token").unwrap());

    scratch.set("empty.token", "   ");
    assert_eq!(
        scratch.store.get_secret("empty.token").unwrap(),
        Some(SecretString::new("   "))
    );
    assert!(!scratch.store.has_secret("empty.token").unwrap());
}

#[test]
fn distinct_service_names_are_isolated() {
    let first = ScratchKeychain::new("isolated-a");
    let second = ScratchKeychain::new("isolated-b");

    first.set("provider.key", "secret-from-a");
    second.set("provider.key", "secret-from-b");

    assert_eq!(
        first.store.get_secret("provider.key").unwrap(),
        Some(SecretString::new("secret-from-a"))
    );
    assert_eq!(
        second.store.get_secret("provider.key").unwrap(),
        Some(SecretString::new("secret-from-b"))
    );

    assert!(first.store.delete_secret("provider.key").unwrap());
    assert_eq!(first.store.get_secret("provider.key").unwrap(), None);
    assert_eq!(
        second.store.get_secret("provider.key").unwrap(),
        Some(SecretString::new("secret-from-b"))
    );
}

#[test]
fn store_works_through_secret_store_trait_object() {
    let scratch = ScratchKeychain::new("trait-object");
    let store: Box<dyn SecretStore> = Box::new(scratch.store.clone());

    scratch.track("api.key");
    store
        .set_secret("api.key", SecretString::new("dyn-secret"))
        .unwrap();
    assert_eq!(
        store.get_secret("api.key").unwrap(),
        Some(SecretString::new("dyn-secret"))
    );
    assert!(store.has_secret("api.key").unwrap());
    assert!(store.delete_secret("api.key").unwrap());
    assert_eq!(store.get_secret("api.key").unwrap(), None);
}

#[test]
fn scratch_guard_cleans_up_entries_after_panic() {
    let service = unique_service("panic-cleanup");
    let service_for_panic = service.clone();
    let result = std::panic::catch_unwind(move || {
        let scratch = ScratchKeychain::with_service(service_for_panic);
        scratch.set("ephemeral.key", "must-not-remain");
        panic!("simulated assertion failure");
    });
    assert!(result.is_err());

    let verifier = MacosSecretStore::new(service).unwrap();
    assert_eq!(verifier.get_secret("ephemeral.key").unwrap(), None);
}
