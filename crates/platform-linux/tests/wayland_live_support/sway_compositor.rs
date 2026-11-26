#![cfg(target_os = "linux")]

//! Real headless Wayland compositor harness (exposing `zwlr_data_control_manager_v1`) plus real
//! external clipboard client helpers (`wl-copy` / `wl-paste`) for verifying the pure-Rust
//! Wayland data-control wire client end-to-end inside Linux containers.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

static NEXT_COMPOSITOR_SEQ: AtomicU64 = AtomicU64::new(1);

pub struct HeadlessCompositor {
    runtime_dir: PathBuf,
    display_name: String,
    socket_path: PathBuf,
    child: Option<Child>,
    external_owners: Vec<Child>,
}

impl HeadlessCompositor {
    /// Launches a real headless Wayland compositor with `zwlr_data_control_manager_v1`.
    ///
    /// Returns `None` if the required compositor or clipboard CLI binaries are not installed.
    pub fn start() -> Option<Self> {
        for bin in ["sway", "wl-copy", "wl-paste"] {
            if Command::new(bin)
                .arg("--version")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_err()
            {
                return None;
            }
        }

        let seq = NEXT_COMPOSITOR_SEQ.fetch_add(1, Ordering::Relaxed);
        let runtime_dir = std::env::temp_dir().join(format!(
            "voicedeck-wl-compositor-{}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&runtime_dir).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&runtime_dir, fs::Permissions::from_mode(0o700)).unwrap();
        }

        let cfg_path = runtime_dir.join("headless.conf");
        fs::write(&cfg_path, "xwayland disable\n").unwrap();

        let child = Command::new("sway")
            .arg("-c")
            .arg(&cfg_path)
            .env("XDG_RUNTIME_DIR", &runtime_dir)
            .env("WLR_BACKENDS", "headless")
            .env("WLR_LIBINPUT_NO_DEVICES", "1")
            .env("WLR_RENDERER", "pixman")
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("DISPLAY")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;

        let deadline = Instant::now() + Duration::from_secs(5);
        let socket_path = loop {
            if let Some(found) = find_wayland_socket(&runtime_dir) {
                break found;
            }
            if Instant::now() >= deadline {
                let mut child = child;
                let _ = child.kill();
                let _ = child.wait();
                let _ = fs::remove_dir_all(&runtime_dir);
                panic!("headless Wayland compositor did not create a wayland-* socket in time");
            }
            thread::sleep(Duration::from_millis(25));
        };

        let display_name = socket_path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();

        Some(Self {
            runtime_dir,
            display_name,
            socket_path,
            child: Some(child),
            external_owners: Vec::new(),
        })
    }

    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    pub fn runtime_dir(&self) -> &Path {
        &self.runtime_dir
    }

    pub fn display_name(&self) -> &str {
        &self.display_name
    }

    /// Spawns a real external clipboard owner (`wl-copy --foreground`) serving `data` as `mime`,
    /// waiting until `wl-paste` observes it so subsequent operations see a settled selection.
    pub fn set_external_clipboard(&mut self, mime: &str, data: &[u8]) {
        let mut child = Command::new("wl-copy")
            .args(["--foreground", "--type", mime])
            .env("XDG_RUNTIME_DIR", &self.runtime_dir)
            .env("WAYLAND_DISPLAY", &self.display_name)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("wl-copy must spawn");
        child
            .stdin
            .take()
            .unwrap()
            .write_all(data)
            .expect("write stdin to wl-copy");
        self.external_owners.push(child);

        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if self.read_clipboard(mime).as_deref() == Some(data) {
                return;
            }
            thread::sleep(Duration::from_millis(15));
        }
        panic!("external clipboard payload did not become readable via wl-paste");
    }

    /// Reads the active Wayland clipboard as `mime` using a fresh `wl-paste` client process.
    pub fn read_clipboard(&self, mime: &str) -> Option<Vec<u8>> {
        read_clipboard_at(&self.runtime_dir, &self.display_name, mime)
    }
}

pub fn read_clipboard_at(runtime_dir: &Path, display_name: &str, mime: &str) -> Option<Vec<u8>> {
    let out = Command::new("wl-paste")
        .args(["--no-newline", "--type", mime])
        .env("XDG_RUNTIME_DIR", runtime_dir)
        .env("WAYLAND_DISPLAY", display_name)
        .stdin(Stdio::null())
        .output()
        .ok()?;
    out.status.success().then_some(out.stdout)
}

pub fn set_external_clipboard_detached(
    runtime_dir: &Path,
    display_name: &str,
    mime: &str,
    data: &[u8],
) -> Child {
    let mut child = Command::new("wl-copy")
        .args(["--foreground", "--type", mime])
        .env("XDG_RUNTIME_DIR", runtime_dir)
        .env("WAYLAND_DISPLAY", display_name)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("wl-copy must spawn");
    child.stdin.take().unwrap().write_all(data).unwrap();
    child
}

fn find_wayland_socket(dir: &Path) -> Option<PathBuf> {
    for entry in fs::read_dir(dir).ok()?.flatten() {
        let name = entry.file_name();
        let text = name.to_string_lossy();
        if text.starts_with("wayland-") && !text.ends_with(".lock") {
            return Some(entry.path());
        }
    }
    None
}

impl Drop for HeadlessCompositor {
    fn drop(&mut self) {
        for mut owner in self.external_owners.drain(..) {
            let _ = owner.kill();
            let _ = owner.wait();
        }
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let _ = fs::remove_dir_all(&self.runtime_dir);
    }
}
