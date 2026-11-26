//! Verifies that `engine-worker` and the compiled macOS `system-speech` helper close inherited
//! file descriptors above stderr on startup, and that concurrent spawns never leave a killed
//! worker's stdout pipe open.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, Barrier, RwLock, mpsc};
use std::thread;
use std::time::Duration;

const WORKER_BIN: &str = env!("CARGO_BIN_EXE_engine-worker");
#[cfg(unix)]
const SYSTEM_SPEECH_ENV: &str = "SYSTEM_SPEECH_WORKER";
const REPLY_MARK: &str = "engine-worker-reply ";
const PROBE_REQUEST: &str =
    r#"{"recognise":{"sampleRateHz":16000,"samples":0,"languages":"is","hotwords":[]}}"#;
const IO_TIMEOUT: Duration = Duration::from_secs(5);
const CONCURRENT_ROUNDS: usize = 16;
const CONCURRENT_WORKERS: usize = 4;

/// Keeps the intentionally-inheritable probe pipe test from overlapping with the concurrent
/// spawn stress test inside the same test process while letting the stress test's threads race
/// freely against each other.
static TEST_PHASE: RwLock<()> = RwLock::new(());

struct RunningWorker {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: Option<BufReader<ChildStdout>>,
}

impl RunningWorker {
    fn spawn() -> Self {
        Self::spawn_program(Path::new(WORKER_BIN))
    }

    fn spawn_program(program: &Path) -> Self {
        let mut child = Command::new(program)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap_or_else(|err| panic!("spawn '{}': {err}", program.display()));
        let stdin = child.stdin.take().expect("worker stdin");
        let stdout = BufReader::new(child.stdout.take().expect("worker stdout"));
        Self {
            child,
            stdin: Some(stdin),
            stdout: Some(stdout),
        }
    }

    fn exchange_probe(&mut self) -> String {
        let stdin = self.stdin.as_mut().expect("worker stdin still open");
        stdin
            .write_all(PROBE_REQUEST.as_bytes())
            .expect("write probe request");
        stdin.write_all(b"\n").expect("write newline");
        stdin.flush().expect("flush probe request");

        let stdout = self.stdout.as_mut().expect("worker stdout still open");
        let mut line = Vec::new();
        loop {
            line.clear();
            let read = stdout
                .read_until(b'\n', &mut line)
                .expect("read worker stdout");
            assert!(read > 0, "worker exited before replying to probe");
            let text = String::from_utf8_lossy(&line);
            if let Some(reply) = text.split_once(REPLY_MARK).map(|(_, rest)| rest.trim()) {
                return reply.to_owned();
            }
        }
    }

    fn shutdown_cleanly(mut self) {
        drop(self.stdin.take());
        let status = self.child.wait().expect("wait for worker exit");
        assert!(
            status.success(),
            "worker should exit cleanly on EOF, got {status}"
        );
    }
}

impl Drop for RunningWorker {
    fn drop(&mut self) {
        drop(self.stdin.take());
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

#[cfg(unix)]
#[test]
fn worker_closes_inherited_file_descriptors_on_startup() {
    assert_program_closes_inherited_fds(Path::new(WORKER_BIN), "engine-worker");
}

#[cfg(unix)]
#[test]
#[ignore = "requires compiled macOS system-speech helper (run `node scripts/system-helpers/build.mjs` or set SYSTEM_SPEECH_WORKER)"]
fn system_speech_closes_inherited_file_descriptors_on_startup() {
    let program = require_system_speech_program();
    assert_program_closes_inherited_fds(&program, "system-speech");
}

#[cfg(unix)]
fn assert_program_closes_inherited_fds(program: &Path, label: &str) {
    let _exclusive = TEST_PHASE.write().unwrap_or_else(|e| e.into_inner());

    let (probe_read, probe_write) = create_inheritable_pipe();
    let mut worker = RunningWorker::spawn_program(program);
    // SAFETY: `probe_write` is a valid descriptor owned by this test and closed once.
    unsafe {
        libc::close(probe_write);
    }

    let reply = worker.exchange_probe();
    assert!(
        reply.contains("no model is loaded"),
        "unexpected {label} reply: {reply}"
    );
    assert!(
        matches!(worker.child.try_wait(), Ok(None)),
        "{label} must still be alive when checking inherited descriptor closure"
    );

    let eof_result = wait_for_pipe_eof(probe_read, IO_TIMEOUT);
    // SAFETY: `probe_read` is a valid descriptor owned by this test and closed once.
    unsafe {
        libc::close(probe_read);
    }
    assert!(
        eof_result.is_ok(),
        "{label} kept inherited pipe write end open while still running: {}",
        eof_result.unwrap_err()
    );
    assert!(
        matches!(worker.child.try_wait(), Ok(None)),
        "{label} should still be running after closing inherited descriptors"
    );

    worker.shutdown_cleanly();
}

#[cfg(unix)]
fn require_system_speech_program() -> std::path::PathBuf {
    if let Some(explicit) = std::env::var_os(SYSTEM_SPEECH_ENV) {
        let path = std::path::PathBuf::from(explicit);
        assert!(
            path.is_file(),
            "{SYSTEM_SPEECH_ENV} does not point to an existing file ({})",
            path.display()
        );
        return path;
    }

    if !cfg!(target_os = "macos") {
        panic!(
            "system-speech helper is only built on macOS; set {SYSTEM_SPEECH_ENV} to run elsewhere"
        );
    }

    let triple = match std::env::consts::ARCH {
        "aarch64" => "aarch64-apple-darwin",
        "x86_64" => "x86_64-apple-darwin",
        other => panic!("unsupported macOS architecture '{other}'"),
    };

    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("target/installer")
        .join(format!("system-speech-{triple}"));
    assert!(
        path.is_file(),
        "helper binary not found at {}; run `node scripts/system-helpers/build.mjs`",
        path.display()
    );
    path
}

#[test]
fn concurrent_workers_do_not_hold_each_others_stdout_open() {
    let _shared = TEST_PHASE.read().unwrap_or_else(|e| e.into_inner());

    for round in 0..CONCURRENT_ROUNDS {
        let barrier = Arc::new(Barrier::new(CONCURRENT_WORKERS));
        let handles: Vec<_> = (0..CONCURRENT_WORKERS)
            .map(|_| {
                let barrier = Arc::clone(&barrier);
                thread::spawn(move || {
                    barrier.wait();
                    RunningWorker::spawn()
                })
            })
            .collect();

        let mut workers: Vec<RunningWorker> = handles
            .into_iter()
            .map(|handle| handle.join().expect("spawn thread panicked"))
            .collect();

        for worker in &mut workers {
            let reply = worker.exchange_probe();
            assert!(
                reply.contains("no model is loaded"),
                "round {round}: unexpected reply: {reply}"
            );
        }

        let mut survivors = workers.split_off(CONCURRENT_WORKERS / 2);
        let killed = workers;

        for mut victim in killed {
            let _ = victim.child.kill();
            let _ = victim.child.wait();
            let mut stdout = victim.stdout.take().expect("victim stdout");
            let (tx, rx) = mpsc::channel();
            let reader = thread::spawn(move || {
                let mut buf = Vec::new();
                let mut total = 0usize;
                let outcome = loop {
                    buf.clear();
                    match stdout.read_until(b'\n', &mut buf) {
                        Ok(0) => break Ok(total),
                        Ok(n) => total += n,
                        Err(err) => break Err(err),
                    }
                };
                let _ = tx.send(outcome);
            });
            match rx.recv_timeout(IO_TIMEOUT) {
                Ok(Ok(_)) => {
                    reader.join().expect("stdout reader panicked");
                }
                Ok(Err(err)) => {
                    drop(survivors);
                    panic!("round {round}: error draining killed worker stdout: {err}");
                }
                Err(_) => {
                    drop(survivors);
                    panic!(
                        "round {round}: killed worker stdout never reached EOF while sibling workers stayed alive"
                    );
                }
            }
        }

        for survivor in &mut survivors {
            let reply = survivor.exchange_probe();
            assert!(
                reply.contains("no model is loaded"),
                "round {round}: survivor reply failed: {reply}"
            );
        }
        for survivor in survivors {
            survivor.shutdown_cleanly();
        }
    }
}

#[cfg(unix)]
fn create_inheritable_pipe() -> (libc::c_int, libc::c_int) {
    let mut fds = [-1 as libc::c_int; 2];
    // SAFETY: `fds` is a valid two-element array for `pipe`.
    assert_eq!(
        unsafe { libc::pipe(fds.as_mut_ptr()) },
        0,
        "pipe() failed: {}",
        std::io::Error::last_os_error()
    );
    // SAFETY: both descriptors were returned by `pipe` above.
    unsafe {
        assert_eq!(libc::fcntl(fds[0], libc::F_SETFD, libc::FD_CLOEXEC), 0);
        assert_eq!(libc::fcntl(fds[1], libc::F_SETFD, 0), 0);
    }
    (fds[0], fds[1])
}

#[cfg(unix)]
fn wait_for_pipe_eof(read_fd: libc::c_int, timeout: Duration) -> Result<(), String> {
    let timeout_ms = libc::c_int::try_from(timeout.as_millis()).unwrap_or(libc::c_int::MAX);
    let mut pfd = libc::pollfd {
        fd: read_fd,
        events: libc::POLLIN,
        revents: 0,
    };
    loop {
        // SAFETY: `pfd` is a valid single `pollfd`.
        let ready = unsafe { libc::poll(&raw mut pfd, 1, timeout_ms) };
        if ready < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(format!("poll failed: {err}"));
        }
        if ready == 0 {
            return Err(format!("timed out after {timeout:?} waiting for pipe EOF"));
        }
        let mut byte = [0u8; 1];
        // SAFETY: `read_fd` is valid and `byte` has length 1.
        let n = unsafe { libc::read(read_fd, byte.as_mut_ptr().cast(), byte.len()) };
        if n == 0 {
            return Ok(());
        }
        if n < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(format!("read failed: {err}"));
        }
        return Err(format!("unexpectedly read {n} byte(s) from probe pipe"));
    }
}
