#![cfg(target_os = "linux")]

//! Ephemeral headless `Xvfb` server launcher shared by live X11 integration tests.

use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::Duration;

use x11rb::rust_connection::RustConnection;

/// Running ephemeral `Xvfb` process that terminates automatically when dropped.
pub struct EphemeralXvfb {
    child: Option<Child>,
    display: String,
}

impl EphemeralXvfb {
    pub fn display(&self) -> &str {
        &self.display
    }

    /// Terminates the `Xvfb` process immediately, for disconnect-handling tests.
    pub fn kill(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Drop for EphemeralXvfb {
    fn drop(&mut self) {
        self.kill();
    }
}

/// Starts a private `Xvfb` instance on the first free display number in `:170..:190`.
/// Returns `None` when `Xvfb` is not installed or no display slot could be opened.
pub fn spawn_ephemeral_xvfb() -> Option<EphemeralXvfb> {
    for num in 170..190 {
        let display = format!(":{num}");
        let Ok(mut child) = Command::new("Xvfb")
            .args([
                &display,
                "-screen",
                "0",
                "640x480x24",
                "-nolisten",
                "tcp",
                "-noreset",
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            return None;
        };
        for _ in 0..30 {
            if RustConnection::connect(Some(&display)).is_ok() {
                return Some(EphemeralXvfb {
                    child: Some(child),
                    display,
                });
            }
            if child.try_wait().ok().flatten().is_some() {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        let _ = child.kill();
        let _ = child.wait();
    }
    None
}
