use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

use dictation_api::SecretStore;
use dictation_types::{AppError, AppResult, ErrorKind, SecretString};
use platform_linux::{
    ATTR_KEY, ATTR_SERVICE, LinuxSecretStore, NO_PROMPT_PATH, SecretBackend, SecretServiceStore,
    SecretServiceTuning, decode_secret_bytes, is_prompt_required, item_attributes, item_label,
    validate_key, validate_service,
};

#[derive(Debug, Default)]
struct State {
    entries: HashMap<BTreeMap<String, String>, (String, Vec<u8>)>,
    fail_with: Option<AppError>,
}

#[derive(Debug, Clone, Default)]
struct FakeBackend {
    state: Arc<Mutex<State>>,
}

impl FakeBackend {
    fn set_failure(&self, err: Option<AppError>) {
        self.state.lock().unwrap().fail_with = err;
    }

    fn insert_raw(&self, attributes: BTreeMap<String, String>, bytes: Vec<u8>) {
        self.state
            .lock()
            .unwrap()
            .entries
            .insert(attributes, ("raw".to_owned(), bytes));
    }

    fn label_of(&self, attributes: &BTreeMap<String, String>) -> Option<String> {
        self.state
            .lock()
            .unwrap()
            .entries
            .get(attributes)
            .map(|(label, _)| label.clone())
    }
}

impl SecretBackend for FakeBackend {
    fn read(&self, attributes: &BTreeMap<String, String>) -> AppResult<Option<Vec<u8>>> {
        let state = self.state.lock().unwrap();
        if let Some(err) = &state.fail_with {
            return Err(err.clone());
        }
        Ok(state.entries.get(attributes).map(|(_, v)| v.clone()))
    }

    fn write(
        &self,
        label: &str,
        attributes: &BTreeMap<String, String>,
        value: &[u8],
    ) -> AppResult<()> {
        let mut state = self.state.lock().unwrap();
        if let Some(err) = &state.fail_with {
            return Err(err.clone());
        }
        state
            .entries
            .insert(attributes.clone(), (label.to_owned(), value.to_vec()));
        Ok(())
    }

    fn delete(&self, attributes: &BTreeMap<String, String>) -> AppResult<bool> {
        let mut state = self.state.lock().unwrap();
        if let Some(err) = &state.fail_with {
            return Err(err.clone());
        }
        Ok(state.entries.remove(attributes).is_some())
    }
}

#[test]
fn empty_whitespace_and_nul_service_or_key_are_rejected() {
    for invalid in ["", "   ", "\t\n", "svc\0bad"] {
        assert_eq!(
            validate_service(invalid).unwrap_err().kind,
            ErrorKind::Validation
        );
        assert_eq!(
            validate_key(invalid).unwrap_err().kind,
            ErrorKind::Validation
        );
        assert_eq!(
            item_attributes(invalid, "api.key").unwrap_err().kind,
            ErrorKind::Validation
        );
        assert_eq!(
            item_attributes("com.voicedeck.desktop", invalid)
                .unwrap_err()
                .kind,
            ErrorKind::Validation
        );
        assert_eq!(
            SecretServiceStore::with_backend(invalid, FakeBackend::default())
                .unwrap_err()
                .kind,
            ErrorKind::Validation
        );
        assert_eq!(
            LinuxSecretStore::new(invalid).unwrap_err().kind,
            ErrorKind::Validation
        );
    }

    let store =
        SecretServiceStore::with_backend("com.voicedeck.desktop", FakeBackend::default()).unwrap();
    for invalid in ["", "  ", "\n", "key\0bad"] {
        assert_eq!(
            store.get_secret(invalid).unwrap_err().kind,
            ErrorKind::Validation
        );
        assert_eq!(
            store
                .set_secret(invalid, SecretString::new("v"))
                .unwrap_err()
                .kind,
            ErrorKind::Validation
        );
        assert_eq!(
            store.delete_secret(invalid).unwrap_err().kind,
            ErrorKind::Validation
        );
        assert_eq!(
            store.has_secret(invalid).unwrap_err().kind,
            ErrorKind::Validation
        );
    }
}

#[test]
fn attributes_and_labels_keep_distinct_service_key_pairs_unambiguous() {
    let attrs = item_attributes("com.voicedeck.desktop", "engine.api_key").unwrap();
    assert_eq!(attrs.len(), 2);
    assert_eq!(
        attrs.get(ATTR_SERVICE).map(String::as_str),
        Some("com.voicedeck.desktop")
    );
    assert_eq!(
        attrs.get(ATTR_KEY).map(String::as_str),
        Some("engine.api_key")
    );
    assert_eq!(
        item_label("com.voicedeck.desktop", "engine.api_key").unwrap(),
        "com.voicedeck.desktop: engine.api_key"
    );

    let a = item_attributes("a:b", "c").unwrap();
    let b = item_attributes("a", "b:c").unwrap();
    assert_ne!(a, b);
}

#[test]
fn prompt_path_sentinel_is_distinguished_from_real_prompt_paths() {
    assert!(!is_prompt_required(NO_PROMPT_PATH));
    assert!(!is_prompt_required(""));
    assert!(is_prompt_required("/org/freedesktop/secrets/prompt/p1"));
}

#[test]
fn store_roundtrip_overwrite_empty_isolation_and_trait_object() {
    let backend = FakeBackend::default();
    let store_a = SecretServiceStore::with_backend("com.voicedeck.a", backend.clone()).unwrap();
    let store_b = SecretServiceStore::with_backend("com.voicedeck.b", backend.clone()).unwrap();
    assert_eq!(store_a.service(), "com.voicedeck.a");

    assert_eq!(store_a.get_secret("k").unwrap(), None);
    assert!(!store_a.has_secret("k").unwrap());
    assert!(!store_a.delete_secret("k").unwrap());

    store_a
        .set_secret("k", SecretString::new("alpha-\u{00e9}-\u{1f511}"))
        .unwrap();
    assert_eq!(
        store_a.get_secret("k").unwrap(),
        Some(SecretString::new("alpha-\u{00e9}-\u{1f511}"))
    );
    assert!(store_a.has_secret("k").unwrap());
    assert_eq!(store_b.get_secret("k").unwrap(), None);
    assert_eq!(
        backend.label_of(&item_attributes("com.voicedeck.a", "k").unwrap()),
        Some("com.voicedeck.a: k".to_owned())
    );

    store_a.set_secret("k", SecretString::new("beta")).unwrap();
    assert_eq!(
        store_a.get_secret("k").unwrap(),
        Some(SecretString::new("beta"))
    );

    store_a.set_secret("empty", SecretString::new("")).unwrap();
    assert_eq!(
        store_a.get_secret("empty").unwrap(),
        Some(SecretString::new(""))
    );
    assert!(!store_a.has_secret("empty").unwrap());

    let dyn_a: Box<dyn SecretStore> = Box::new(store_a);
    assert!(dyn_a.delete_secret("k").unwrap());
    assert!(!dyn_a.delete_secret("k").unwrap());
    assert_eq!(dyn_a.get_secret("k").unwrap(), None);
}

#[test]
fn invalid_utf8_and_backend_errors_return_secret_store_error() {
    let backend = FakeBackend::default();
    let store = SecretServiceStore::with_backend("com.voicedeck.desktop", backend.clone()).unwrap();
    let attrs = item_attributes("com.voicedeck.desktop", "corrupt").unwrap();
    backend.insert_raw(attrs, vec![0xFF, 0xFE]);

    assert_eq!(
        decode_secret_bytes(vec![0xFF]).unwrap_err().kind,
        ErrorKind::SecretStore
    );
    assert_eq!(
        store.get_secret("corrupt").unwrap_err().kind,
        ErrorKind::SecretStore
    );
    assert_eq!(
        store.has_secret("corrupt").unwrap_err().kind,
        ErrorKind::SecretStore
    );

    backend.set_failure(Some(AppError::secret("daemon unavailable")));
    assert_eq!(
        store.get_secret("k").unwrap_err().kind,
        ErrorKind::SecretStore
    );
    assert_eq!(
        store
            .set_secret("k", SecretString::new("v"))
            .unwrap_err()
            .kind,
        ErrorKind::SecretStore
    );
    assert_eq!(
        store.delete_secret("k").unwrap_err().kind,
        ErrorKind::SecretStore
    );
    assert_eq!(
        store.has_secret("k").unwrap_err().kind,
        ErrorKind::SecretStore
    );
}

#[test]
fn linux_secret_store_validates_tuning_and_reports_unsupported_off_linux() {
    let bad_tuning = SecretServiceTuning {
        dbus_timeout_ms: 0,
        prompt_timeout_ms: 1000,
    };
    assert_eq!(
        LinuxSecretStore::with_tuning("com.voicedeck.desktop", bad_tuning)
            .unwrap_err()
            .kind,
        ErrorKind::Validation
    );

    #[cfg(not(target_os = "linux"))]
    {
        assert_eq!(
            LinuxSecretStore::new("com.voicedeck.desktop")
                .unwrap_err()
                .kind,
            ErrorKind::Unsupported
        );
    }
}
