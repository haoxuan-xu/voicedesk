#![cfg(target_os = "linux")]

//! Integration test running `LinuxSecretStore` against a real headless Secret Service keyring
//! daemon on an isolated D-Bus session bus.

mod secrets_live_support;

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use dictation_api::SecretStore;
use dictation_types::SecretString;
use futures_lite::future::block_on;
use platform_linux::{DEFAULT_COLLECTION_PATH, LinuxSecretStore, SECRET_SERVICE_DESTINATION};
use secrets_live_support::{TestSessionBus, fast_secrets_tuning};

static NEXT_DIR_SEQ: AtomicU64 = AtomicU64::new(1);

struct HeadlessKeyring {
    bus: TestSessionBus,
    daemon: Child,
    root_dir: PathBuf,
}

impl HeadlessKeyring {
    fn start() -> Self {
        let bus = TestSessionBus::start_private();
        let seq = NEXT_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let root_dir = std::env::temp_dir().join(format!(
            "voicedeck-keyring-test-{}-{seq}",
            std::process::id()
        ));
        let data_dir = root_dir.join("data");
        let runtime_dir = root_dir.join("runtime");
        let control_dir = runtime_dir.join("keyring");
        fs::create_dir_all(&data_dir).unwrap();
        fs::create_dir_all(&runtime_dir).unwrap();
        fs::set_permissions(&runtime_dir, fs::Permissions::from_mode(0o700)).unwrap();

        let mut daemon = Command::new("gnome-keyring-daemon")
            .args([
                "--foreground",
                "--replace",
                "--unlock",
                "--components=secrets",
                &format!("--control-directory={}", control_dir.display()),
            ])
            .env("DBUS_SESSION_BUS_ADDRESS", bus.address())
            .env("XDG_DATA_HOME", &data_dir)
            .env("XDG_RUNTIME_DIR", &runtime_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("keyring daemon must be installed to run live keyring tests");

        {
            let mut stdin = daemon.stdin.take().expect("stdin pipe");
            stdin.write_all(b"test-keyring-pass\n").unwrap();
        }

        let stdout = daemon.stdout.take().expect("stdout pipe");
        let mut reader = BufReader::new(stdout);
        let mut ready_line = String::new();
        reader
            .read_line(&mut ready_line)
            .expect("failed to read keyring daemon readiness output");
        assert!(
            !ready_line.trim().is_empty(),
            "keyring daemon closed stdout before reporting readiness"
        );

        wait_until_secret_service_ready(bus.address(), &mut daemon, Duration::from_secs(5));

        Self {
            bus,
            daemon,
            root_dir,
        }
    }

    fn bus_address(&self) -> &str {
        self.bus.address()
    }
}

impl Drop for HeadlessKeyring {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
        let _ = fs::remove_dir_all(&self.root_dir);
    }
}

fn wait_until_secret_service_ready(bus_address: &str, daemon: &mut Child, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    loop {
        if let Ok(Some(status)) = daemon.try_wait() {
            let mut stderr = String::new();
            if let Some(mut err) = daemon.stderr.take() {
                let _ = err.read_to_string(&mut stderr);
            }
            panic!("headless keyring daemon exited early ({status}): {stderr}");
        }
        let attempt: Result<(), String> = block_on(async {
            let conn = zbus::connection::Builder::address(bus_address)
                .map_err(|e| format!("address: {e}"))?
                .build()
                .await
                .map_err(|e| format!("connect: {e}"))?;
            let owned: bool = conn
                .call_method(
                    Some("org.freedesktop.DBus"),
                    "/org/freedesktop/DBus",
                    Some("org.freedesktop.DBus"),
                    "NameHasOwner",
                    &(SECRET_SERVICE_DESTINATION,),
                )
                .await
                .map_err(|e| format!("NameHasOwner: {e}"))?
                .body()
                .deserialize()
                .map_err(|e| format!("NameHasOwner body: {e}"))?;
            if !owned {
                return Err("org.freedesktop.secrets has no owner yet".to_owned());
            }
            let reply = conn
                .call_method(
                    Some(SECRET_SERVICE_DESTINATION),
                    DEFAULT_COLLECTION_PATH,
                    Some("org.freedesktop.DBus.Properties"),
                    "Get",
                    &("org.freedesktop.Secret.Collection", "Locked"),
                )
                .await
                .map_err(|e| format!("Locked: {e}"))?;
            let _val: zbus::zvariant::OwnedValue = reply
                .body()
                .deserialize()
                .map_err(|e| format!("Locked body: {e}"))?;
            Ok(())
        });
        match attempt {
            Ok(()) => return,
            Err(err) if Instant::now() >= deadline => {
                let _ = daemon.kill();
                let _ = daemon.wait();
                let mut stderr = String::new();
                if let Some(mut err_pipe) = daemon.stderr.take() {
                    let _ = err_pipe.read_to_string(&mut stderr);
                }
                panic!(
                    "headless keyring daemon did not expose {DEFAULT_COLLECTION_PATH} within {timeout:?}: last_error={err}; stderr={stderr}"
                );
            }
            Err(_) => thread::sleep(Duration::from_millis(50)),
        }
    }
}

#[test]
fn real_headless_keyring_roundtrip_overwrite_empty_delete_and_isolation() {
    let keyring = HeadlessKeyring::start();

    let store_a = LinuxSecretStore::for_service(
        "com.voicedeck.live.alpha",
        Some(keyring.bus_address().to_owned()),
        SECRET_SERVICE_DESTINATION,
        fast_secrets_tuning(),
    )
    .unwrap();
    let store_b = LinuxSecretStore::for_service(
        "com.voicedeck.live.beta",
        Some(keyring.bus_address().to_owned()),
        SECRET_SERVICE_DESTINATION,
        fast_secrets_tuning(),
    )
    .unwrap();

    assert_eq!(store_a.get_secret("api.key").unwrap(), None);
    assert!(!store_a.has_secret("api.key").unwrap());
    assert!(!store_a.delete_secret("api.key").unwrap());

    store_a
        .set_secret(
            "api.key",
            SecretString::new("sk-live-one-\u{00e9}-\u{1f511}"),
        )
        .unwrap();
    assert_eq!(
        store_a.get_secret("api.key").unwrap(),
        Some(SecretString::new("sk-live-one-\u{00e9}-\u{1f511}"))
    );
    assert!(store_a.has_secret("api.key").unwrap());
    assert_eq!(store_b.get_secret("api.key").unwrap(), None);

    store_a
        .set_secret("api.key", SecretString::new("sk-live-two"))
        .unwrap();
    assert_eq!(
        store_a.get_secret("api.key").unwrap(),
        Some(SecretString::new("sk-live-two"))
    );
    assert_eq!(
        count_matching_items(keyring.bus_address(), "com.voicedeck.live.alpha", "api.key"),
        1
    );

    store_b
        .set_secret("api.key", SecretString::new("sk-beta-only"))
        .unwrap();
    assert_eq!(
        store_a.get_secret("api.key").unwrap(),
        Some(SecretString::new("sk-live-two"))
    );
    assert_eq!(
        store_b.get_secret("api.key").unwrap(),
        Some(SecretString::new("sk-beta-only"))
    );

    store_a
        .set_secret("empty.key", SecretString::new(""))
        .unwrap();
    assert_eq!(
        store_a.get_secret("empty.key").unwrap(),
        Some(SecretString::new(""))
    );
    assert!(!store_a.has_secret("empty.key").unwrap());

    assert!(store_a.delete_secret("api.key").unwrap());
    assert!(!store_a.delete_secret("api.key").unwrap());
    assert_eq!(store_a.get_secret("api.key").unwrap(), None);
    assert_eq!(
        store_b.get_secret("api.key").unwrap(),
        Some(SecretString::new("sk-beta-only"))
    );

    assert!(store_a.delete_secret("empty.key").unwrap());
    assert!(store_b.delete_secret("api.key").unwrap());
}

fn count_matching_items(bus_address: &str, service: &str, key: &str) -> usize {
    block_on(async {
        let conn = zbus::connection::Builder::address(bus_address)
            .unwrap()
            .build()
            .await
            .unwrap();
        let mut query = std::collections::HashMap::new();
        query.insert("service", service);
        query.insert("key", key);
        let reply = conn
            .call_method(
                Some(SECRET_SERVICE_DESTINATION),
                DEFAULT_COLLECTION_PATH,
                Some("org.freedesktop.Secret.Collection"),
                "SearchItems",
                &(query,),
            )
            .await
            .unwrap();
        let items: Vec<zbus::zvariant::OwnedObjectPath> = reply.body().deserialize().unwrap();
        items.len()
    })
}
