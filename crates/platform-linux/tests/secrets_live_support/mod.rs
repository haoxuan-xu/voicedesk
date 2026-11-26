#![cfg(target_os = "linux")]
#![allow(dead_code)]

pub mod mock_secrets;
pub mod mock_secrets_objects;

use std::env;
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use platform_linux::SecretServiceTuning;

static NEXT_SERVICE_SEQ: AtomicU64 = AtomicU64::new(1);

/// Session D-Bus handle for Secret Service integration tests.
///
/// Reuses `DBUS_SESSION_BUS_ADDRESS` when the test runner already provided a session bus (for
/// example under `dbus-run-session`), or spawns a private `dbus-daemon --session` for the
/// lifetime of the guard when none is running.
pub struct TestSessionBus {
    address: String,
    daemon: Option<Child>,
}

impl TestSessionBus {
    pub fn start() -> Self {
        if let Ok(address) = env::var("DBUS_SESSION_BUS_ADDRESS") {
            let trimmed = address.trim();
            if !trimmed.is_empty() {
                return Self {
                    address: trimmed.to_owned(),
                    daemon: None,
                };
            }
        }
        Self::start_private()
    }

    /// Always spawns an isolated `dbus-daemon --session` regardless of the ambient environment,
    /// used when hosting the well-known `org.freedesktop.secrets` name directly.
    pub fn start_private() -> Self {
        let mut child = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address=1"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("dbus-daemon must be installed to run Secret Service tests");

        let stdout = child.stdout.take().expect("stdout pipe");
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        reader
            .read_line(&mut line)
            .expect("failed to read dbus-daemon address");
        let address = line.trim().to_owned();
        assert!(!address.is_empty(), "dbus-daemon printed an empty address");

        Self {
            address,
            daemon: Some(child),
        }
    }

    pub fn address(&self) -> &str {
        &self.address
    }

    pub fn unique_destination(&self, tag: &str) -> String {
        let seq = NEXT_SERVICE_SEQ.fetch_add(1, Ordering::Relaxed);
        format!("org.voicedeck.test.{tag}_{}_{}", std::process::id(), seq)
    }
}

impl Drop for TestSessionBus {
    fn drop(&mut self) {
        if let Some(mut child) = self.daemon.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

pub fn fast_secrets_tuning() -> SecretServiceTuning {
    SecretServiceTuning {
        dbus_timeout_ms: 3000,
        prompt_timeout_ms: 3000,
    }
}
