#![cfg(target_os = "linux")]

//! End-to-end tests for `LinuxSecretStore` against a mock `org.freedesktop.secrets` service over
//! a real D-Bus session bus.

mod secrets_live_support;

use dictation_api::SecretStore;
use dictation_types::{ErrorKind, SecretString};
use platform_linux::{LinuxSecretStore, SECRET_CONTENT_TYPE, SecretServiceTuning};
use secrets_live_support::mock_secrets::{
    ActionPromptBehavior, MockSecretsState, RunningMockSecrets, UnlockBehavior,
};
use secrets_live_support::{TestSessionBus, fast_secrets_tuning};

#[test]
fn write_read_overwrite_empty_delete_has_missing_and_service_isolation() {
    let bus = TestSessionBus::start();
    let dest = bus.unique_destination("SecretsBasic");
    let server = RunningMockSecrets::start(bus.address(), &dest, MockSecretsState::default());

    let store_a = LinuxSecretStore::for_service(
        "com.voicedeck.alpha",
        Some(bus.address().to_owned()),
        &dest,
        fast_secrets_tuning(),
    )
    .unwrap();
    let store_b = LinuxSecretStore::for_service(
        "com.voicedeck.beta",
        Some(bus.address().to_owned()),
        &dest,
        fast_secrets_tuning(),
    )
    .unwrap();

    assert_eq!(store_a.get_secret("engine.api_key").unwrap(), None);
    assert!(!store_a.has_secret("engine.api_key").unwrap());
    assert!(!store_a.delete_secret("engine.api_key").unwrap());

    store_a
        .set_secret(
            "engine.api_key",
            SecretString::new("sk-first-\u{00e9}-\u{1f511}"),
        )
        .unwrap();
    assert_eq!(
        store_a.get_secret("engine.api_key").unwrap(),
        Some(SecretString::new("sk-first-\u{00e9}-\u{1f511}"))
    );
    assert!(store_a.has_secret("engine.api_key").unwrap());
    assert_eq!(store_b.get_secret("engine.api_key").unwrap(), None);
    assert!(!store_b.has_secret("engine.api_key").unwrap());

    {
        let st = server.state.lock().unwrap();
        assert_eq!(st.items.len(), 1);
        assert_eq!(st.items[0].label, "com.voicedeck.alpha: engine.api_key");
        assert_eq!(st.items[0].content_type, SECRET_CONTENT_TYPE);
        assert_eq!(
            st.items[0].attributes.get("service").map(String::as_str),
            Some("com.voicedeck.alpha")
        );
        assert_eq!(
            st.items[0].attributes.get("key").map(String::as_str),
            Some("engine.api_key")
        );
    }

    store_a
        .set_secret("engine.api_key", SecretString::new("sk-second"))
        .unwrap();
    assert_eq!(
        store_a.get_secret("engine.api_key").unwrap(),
        Some(SecretString::new("sk-second"))
    );
    assert_eq!(server.state.lock().unwrap().items.len(), 1);

    store_b
        .set_secret("engine.api_key", SecretString::new("sk-beta"))
        .unwrap();
    assert_eq!(
        store_a.get_secret("engine.api_key").unwrap(),
        Some(SecretString::new("sk-second"))
    );
    assert_eq!(
        store_b.get_secret("engine.api_key").unwrap(),
        Some(SecretString::new("sk-beta"))
    );

    store_a
        .set_secret("empty.key", SecretString::new(""))
        .unwrap();
    assert_eq!(
        store_a.get_secret("empty.key").unwrap(),
        Some(SecretString::new(""))
    );
    assert!(!store_a.has_secret("empty.key").unwrap());

    assert!(store_a.delete_secret("engine.api_key").unwrap());
    assert!(!store_a.delete_secret("engine.api_key").unwrap());
    assert_eq!(store_a.get_secret("engine.api_key").unwrap(), None);
    assert_eq!(
        store_b.get_secret("engine.api_key").unwrap(),
        Some(SecretString::new("sk-beta"))
    );

    let st = server.state.lock().unwrap();
    assert!(st.sessions_opened > 0);
    assert_eq!(st.sessions_opened, st.sessions_closed);
    assert!(st.active_sessions.is_empty());
}

#[test]
fn locked_collection_unlocks_immediately_and_via_prompt() {
    let bus = TestSessionBus::start();
    let dest = bus.unique_destination("SecretsUnlock");
    let server = RunningMockSecrets::start(
        bus.address(),
        &dest,
        MockSecretsState {
            collection_locked: true,
            unlock_behavior: UnlockBehavior::Immediate,
            ..Default::default()
        },
    );

    let store = LinuxSecretStore::for_service(
        "com.voicedeck.desktop",
        Some(bus.address().to_owned()),
        &dest,
        fast_secrets_tuning(),
    )
    .unwrap();

    store
        .set_secret("k1", SecretString::new("value-1"))
        .unwrap();
    assert_eq!(server.state.lock().unwrap().unlock_calls, 1);
    assert!(!server.state.lock().unwrap().collection_locked);

    server.set_collection_locked(true);
    server.set_unlock_behavior(UnlockBehavior::PromptApprove);
    assert_eq!(
        store.get_secret("k1").unwrap(),
        Some(SecretString::new("value-1"))
    );
    assert_eq!(server.state.lock().unwrap().unlock_calls, 2);
    assert_eq!(server.state.lock().unwrap().prompts_triggered, 1);
    assert!(!server.state.lock().unwrap().collection_locked);

    server.set_all_items_locked(true);
    assert_eq!(
        store.get_secret("k1").unwrap(),
        Some(SecretString::new("value-1"))
    );
    assert_eq!(server.state.lock().unwrap().unlock_calls, 3);
    assert_eq!(server.state.lock().unwrap().prompts_triggered, 2);
}

#[test]
fn cancelled_unlock_prompt_fails_every_operation_without_faking_success() {
    let bus = TestSessionBus::start();
    let dest = bus.unique_destination("SecretsCancel");
    let server = RunningMockSecrets::start(
        bus.address(),
        &dest,
        MockSecretsState {
            collection_locked: false,
            unlock_behavior: UnlockBehavior::PromptCancel,
            ..Default::default()
        },
    );

    let store = LinuxSecretStore::for_service(
        "com.voicedeck.desktop",
        Some(bus.address().to_owned()),
        &dest,
        fast_secrets_tuning(),
    )
    .unwrap();

    store
        .set_secret("k1", SecretString::new("existing"))
        .unwrap();
    server.set_collection_locked(true);

    assert_eq!(
        store.get_secret("k1").unwrap_err().kind,
        ErrorKind::SecretStore
    );
    assert_eq!(
        store.has_secret("k1").unwrap_err().kind,
        ErrorKind::SecretStore
    );
    assert_eq!(
        store
            .set_secret("k1", SecretString::new("new"))
            .unwrap_err()
            .kind,
        ErrorKind::SecretStore
    );
    assert_eq!(
        store.delete_secret("k1").unwrap_err().kind,
        ErrorKind::SecretStore
    );

    assert_eq!(server.state.lock().unwrap().prompts_triggered, 4);
    assert!(server.state.lock().unwrap().collection_locked);

    server.set_collection_locked(false);
    assert_eq!(
        store.get_secret("k1").unwrap(),
        Some(SecretString::new("existing"))
    );
}

#[test]
fn create_and_delete_prompts_handle_approval_and_cancellation() {
    let bus = TestSessionBus::start();
    let dest = bus.unique_destination("SecretsActionPrompts");
    let server = RunningMockSecrets::start(bus.address(), &dest, MockSecretsState::default());

    let store = LinuxSecretStore::for_service(
        "com.voicedeck.desktop",
        Some(bus.address().to_owned()),
        &dest,
        fast_secrets_tuning(),
    )
    .unwrap();

    server.set_create_prompt(ActionPromptBehavior::Cancel);
    assert_eq!(
        store
            .set_secret("k1", SecretString::new("secret"))
            .unwrap_err()
            .kind,
        ErrorKind::SecretStore
    );
    assert_eq!(store.get_secret("k1").unwrap(), None);

    server.set_create_prompt(ActionPromptBehavior::Approve);
    store.set_secret("k1", SecretString::new("secret")).unwrap();
    assert_eq!(
        store.get_secret("k1").unwrap(),
        Some(SecretString::new("secret"))
    );

    server.set_delete_prompt(ActionPromptBehavior::Cancel);
    assert_eq!(
        store.delete_secret("k1").unwrap_err().kind,
        ErrorKind::SecretStore
    );
    assert_eq!(
        store.get_secret("k1").unwrap(),
        Some(SecretString::new("secret"))
    );

    server.set_delete_prompt(ActionPromptBehavior::Approve);
    assert!(store.delete_secret("k1").unwrap());
    assert_eq!(store.get_secret("k1").unwrap(), None);
}

#[test]
fn stalled_or_deceptive_unlock_and_prompt_timeout_fail_cleanly() {
    let bus = TestSessionBus::start();
    let dest = bus.unique_destination("SecretsUnlockFaults");
    let server = RunningMockSecrets::start(
        bus.address(),
        &dest,
        MockSecretsState {
            collection_locked: true,
            unlock_behavior: UnlockBehavior::RefuseWithoutPrompt,
            ..Default::default()
        },
    );

    let short_tuning = SecretServiceTuning {
        dbus_timeout_ms: 2000,
        prompt_timeout_ms: 200,
    };
    let store = LinuxSecretStore::for_service(
        "com.voicedeck.desktop",
        Some(bus.address().to_owned()),
        &dest,
        short_tuning,
    )
    .unwrap();

    assert_eq!(
        store.get_secret("k1").unwrap_err().kind,
        ErrorKind::SecretStore
    );

    server.set_unlock_behavior(UnlockBehavior::PromptApproveWithoutUnlocking);
    assert_eq!(
        store.get_secret("k1").unwrap_err().kind,
        ErrorKind::SecretStore
    );

    server.set_unlock_behavior(UnlockBehavior::PromptTimeout);
    assert_eq!(
        store.get_secret("k1").unwrap_err().kind,
        ErrorKind::SecretStore
    );
    assert_eq!(server.state.lock().unwrap().prompts_dismissed, 1);
}

#[test]
fn missing_service_missing_default_collection_and_bad_bus_return_secret_store_error() {
    let bus = TestSessionBus::start();

    let absent_dest = bus.unique_destination("MissingSecrets");
    let absent_store = LinuxSecretStore::for_service(
        "com.voicedeck.desktop",
        Some(bus.address().to_owned()),
        &absent_dest,
        fast_secrets_tuning(),
    )
    .unwrap();
    assert_eq!(
        absent_store.get_secret("k").unwrap_err().kind,
        ErrorKind::SecretStore
    );
    assert_eq!(
        absent_store
            .set_secret("k", SecretString::new("v"))
            .unwrap_err()
            .kind,
        ErrorKind::SecretStore
    );
    assert_eq!(
        absent_store.delete_secret("k").unwrap_err().kind,
        ErrorKind::SecretStore
    );
    assert_eq!(
        absent_store.has_secret("k").unwrap_err().kind,
        ErrorKind::SecretStore
    );

    let no_default_dest = bus.unique_destination("NoDefaultCollection");
    let _no_default_server = RunningMockSecrets::start(
        bus.address(),
        &no_default_dest,
        MockSecretsState {
            expose_default_collection: false,
            ..Default::default()
        },
    );
    let no_default_store = LinuxSecretStore::for_service(
        "com.voicedeck.desktop",
        Some(bus.address().to_owned()),
        &no_default_dest,
        fast_secrets_tuning(),
    )
    .unwrap();
    assert_eq!(
        no_default_store.get_secret("k").unwrap_err().kind,
        ErrorKind::SecretStore
    );
    assert_eq!(
        no_default_store
            .set_secret("k", SecretString::new("v"))
            .unwrap_err()
            .kind,
        ErrorKind::SecretStore
    );

    let bad_bus_store = LinuxSecretStore::for_service(
        "com.voicedeck.desktop",
        Some("unix:path=/nonexistent/voicedeck-test-bus.sock".to_owned()),
        &absent_dest,
        fast_secrets_tuning(),
    )
    .unwrap();
    assert_eq!(
        bad_bus_store.get_secret("k").unwrap_err().kind,
        ErrorKind::SecretStore
    );
}
