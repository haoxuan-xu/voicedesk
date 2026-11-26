use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use dictation_types::{LlmCaps, LlmMessage, LlmRequest, ProviderId};
use llm_local::{LlmLocalConfig, SubprocessCommand, SubprocessLlmEngine};

pub const PATIENCE: Duration = Duration::from_secs(10);
static TEMP_COUNTER: AtomicUsize = AtomicUsize::new(1);

pub fn temp_file(label: &str) -> PathBuf {
    let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let path = env::temp_dir().join(format!(
        "llm-local-test-{}-{}-{label}",
        std::process::id(),
        seq
    ));
    let _ = fs::remove_file(&path);
    path
}

pub fn default_config() -> LlmLocalConfig {
    LlmLocalConfig {
        handshake_timeout_ms: 5_000,
        availability_timeout_ms: 5_000,
        idle_timeout_ms: 5_000,
        ..LlmLocalConfig::bundled().unwrap()
    }
}

pub fn helper_command(
    mode: &str,
    marker: Option<&Path>,
    state: Option<&Path>,
) -> SubprocessCommand {
    let mut args = vec!["--helper".to_owned(), format!("--mode={mode}")];
    if let Some(path) = marker {
        args.push(format!("--marker={}", path.display()));
    }
    if let Some(path) = state {
        args.push(format!("--state={}", path.display()));
    }
    SubprocessCommand::new(env::current_exe().expect("test binary path")).with_args(args)
}

pub fn engine_with(command: SubprocessCommand, config: LlmLocalConfig) -> SubprocessLlmEngine {
    SubprocessLlmEngine::new(
        ProviderId::new("test-local-llm"),
        LlmCaps::new(true, true),
        command,
        config,
    )
    .expect("valid test engine")
}

pub fn user_request(text: &str) -> LlmRequest {
    LlmRequest::new(vec![LlmMessage::user(text)])
}

pub fn wait_for_marker_pid(marker: &Path) -> String {
    let started = Instant::now();
    loop {
        if let Ok(content) = fs::read_to_string(marker) {
            let trimmed = content.trim();
            if !trimmed.is_empty() {
                return trimmed.to_owned();
            }
        }
        assert!(
            started.elapsed() < PATIENCE,
            "marker '{}' was never written",
            marker.display()
        );
        thread::sleep(Duration::from_millis(5));
    }
}

pub fn is_running(pid: &str) -> bool {
    #[cfg(unix)]
    return Command::new("kill")
        .args(["-0", pid])
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success());
    #[cfg(windows)]
    return Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/NH"])
        .output()
        .is_ok_and(|out| {
            String::from_utf8_lossy(&out.stdout)
                .split_whitespace()
                .any(|token| token == pid)
        });
}

pub fn wait_until_exited(pid: &str) {
    let started = Instant::now();
    while is_running(pid) {
        assert!(
            started.elapsed() < PATIENCE,
            "helper process {pid} is still running"
        );
        thread::sleep(Duration::from_millis(10));
    }
}

/// Terminates a running helper externally (simulating an OS/OOM kill while idle) and waits
/// until the OS reports the process has terminated (including as an unreaped zombie on Unix).
pub fn kill_externally(pid: &str) {
    #[cfg(unix)]
    {
        let status = Command::new("kill")
            .args(["-9", pid])
            .stderr(Stdio::null())
            .status()
            .expect("kill command");
        assert!(status.success(), "could not kill helper {pid}");
        let started = Instant::now();
        loop {
            let output = Command::new("ps")
                .args(["-o", "state=", "-p", pid])
                .output()
                .expect("ps command");
            let state = String::from_utf8_lossy(&output.stdout);
            let trimmed = state.trim();
            if trimmed.is_empty() || trimmed.starts_with('Z') {
                return;
            }
            assert!(
                started.elapsed() < PATIENCE,
                "helper {pid} did not terminate (state={trimmed:?})"
            );
            thread::sleep(Duration::from_millis(5));
        }
    }
    #[cfg(windows)]
    {
        let status = Command::new("taskkill")
            .args(["/F", "/PID", pid])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .expect("taskkill command");
        assert!(status.success(), "could not terminate helper {pid}");
        wait_until_exited(pid);
    }
}
