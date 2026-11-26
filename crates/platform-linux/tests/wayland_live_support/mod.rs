#![cfg(target_os = "linux")]
#![allow(dead_code)]

pub mod mock_portal;
pub mod mock_remote_desktop_portal;
pub mod mock_shortcuts_portal;
pub mod mock_wayland;
pub mod mock_wayland_wire;
pub mod sway_compositor;

use std::env;
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use platform_linux::{InsertionTuning, PlatformConfig, WaylandTuning};

static NEXT_SERVICE_SEQ: AtomicU64 = AtomicU64::new(1);

/// Session D-Bus handle for portal integration tests.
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

        let mut child = Command::new("dbus-daemon")
            .args(["--session", "--nofork", "--print-address=1"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("dbus-daemon must be installed to run portal tests without dbus-run-session");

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

pub fn fast_wayland_tuning() -> WaylandTuning {
    WaylandTuning {
        portal_connect_timeout_ms: 3000,
        portal_authorization_timeout_ms: 3000,
        paste_modifier_delay_ms: 0,
    }
}

pub fn fast_insertion_tuning() -> InsertionTuning {
    let mut cfg = PlatformConfig::bundled().unwrap().insertion;
    cfg.restore_quiet_after_read_ms = 80;
    cfg.restore_unread_timeout_ms = 400;
    cfg.restore_after_failed_paste_ms = 80;
    cfg.replace_key_interval_ms = 0;
    cfg.typing_key_interval_ms = 0;
    cfg.clipboard_start_timeout_ms = 3000;
    cfg.clipboard_request_timeout_ms = 1500;
    cfg
}
