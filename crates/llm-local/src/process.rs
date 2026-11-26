use std::collections::VecDeque;
use std::io::{self, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use dictation_types::{AppError, AppResult};

use crate::wire::{REPLY_PREFIX, Request, read_raw_line, split_prefix, write_request};

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OpState {
    Idle,
    Running(u64),
    Cancelled,
}

enum RawEvent {
    Reply(Vec<u8>),
    Eof,
    IoError(String),
}

struct Inbox {
    state: OpState,
    events: VecDeque<RawEvent>,
    closed: bool,
}

pub(crate) enum RecvOutcome {
    Line(Vec<u8>),
    Eof,
    IoError(String),
    TimedOut,
    Cancelled,
}

/// Shared handle letting another thread cancel one active operation without holding locks
/// across blocking I/O.
pub(crate) struct ProcessControl {
    process: Mutex<Child>,
    inbox: Mutex<Inbox>,
    wake: Condvar,
}

impl ProcessControl {
    /// Cancels the operation only if it still owns `expected_generation`, preventing a late
    /// interrupt from killing a helper that has already moved on to another request.
    pub(crate) fn cancel(&self, expected_generation: u64) {
        let should_kill = {
            let mut inbox = lock(&self.inbox);
            if inbox.state == OpState::Running(expected_generation) {
                inbox.state = OpState::Cancelled;
                self.wake.notify_all();
                true
            } else {
                false
            }
        };
        if should_kill {
            lock(&self.process).kill().ok();
        }
    }

    pub(crate) fn is_cancelled(&self) -> bool {
        lock(&self.inbox).state == OpState::Cancelled
    }
}

static SPAWN_LOCK: Mutex<()> = Mutex::new(());

/// A running helper subprocess paired with dedicated stdout and stderr reader threads.
pub(crate) struct HelperProcess {
    stdin: Option<ChildStdin>,
    control: Arc<ProcessControl>,
    reader: Option<JoinHandle<()>>,
    stderr_reader: Option<JoinHandle<()>>,
    stopped: bool,
}

impl HelperProcess {
    pub(crate) fn spawn(program: &Path, args: &[String]) -> AppResult<Self> {
        Self::spawn_with_prefix(program, args, REPLY_PREFIX, "llm-local-stdout")
    }

    pub(crate) fn spawn_with_prefix(
        program: &Path,
        args: &[String],
        reply_prefix: &'static str,
        reader_thread_name: &str,
    ) -> AppResult<Self> {
        let mut command = Command::new(program);
        command
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        without_console_window(&mut command);
        let mut child = {
            let _spawn_guard = lock(&SPAWN_LOCK);
            command.spawn()
        }
        .map_err(|err| {
            log::error!(
                target: "llm_local",
                "Local LLM helper '{}' could not be started: {err}",
                program.display()
            );
            if err.kind() == io::ErrorKind::NotFound {
                AppError::not_found(format!(
                    "local LLM helper '{}' was not found: {err}",
                    program.display()
                ))
            } else {
                AppError::llm(format!(
                    "could not start local LLM helper '{}': {err}",
                    program.display()
                ))
            }
        })?;
        let label = program
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| program.display().to_string());
        let stderr_reader = child.stderr.take().and_then(|stderr| {
            let stderr_label = label.clone();
            thread::Builder::new()
                .name("llm-local-stderr".to_owned())
                .spawn(move || forward_stderr(stderr, stderr_label))
                .map_err(|err| {
                    log::warn!(
                        target: "llm_local",
                        "Could not start local LLM stderr reader thread: {err}"
                    );
                })
                .ok()
        });
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            child.kill().ok();
            child.wait().ok();
            if let Some(reader) = stderr_reader {
                reader.join().ok();
            }
            return Err(AppError::internal(
                "local LLM helper started without stdin or stdout pipes",
            ));
        };

        let control = Arc::new(ProcessControl {
            process: Mutex::new(child),
            inbox: Mutex::new(Inbox {
                state: OpState::Idle,
                events: VecDeque::new(),
                closed: false,
            }),
            wake: Condvar::new(),
        });
        let reader_control = Arc::clone(&control);
        let reader = match thread::Builder::new()
            .name(reader_thread_name.to_owned())
            .spawn(move || read_stdout_loop(stdout, reply_prefix, &label, &reader_control))
        {
            Ok(reader) => reader,
            Err(err) => {
                {
                    let mut child = lock(&control.process);
                    child.kill().ok();
                    child.wait().ok();
                }
                if let Some(stderr_reader) = stderr_reader {
                    stderr_reader.join().ok();
                }
                return Err(AppError::internal(format!(
                    "could not start local LLM stdout reader thread: {err}"
                )));
            }
        };

        Ok(Self {
            stdin: Some(stdin),
            control,
            reader: Some(reader),
            stderr_reader,
            stopped: false,
        })
    }

    pub(crate) fn control(&self) -> Arc<ProcessControl> {
        Arc::clone(&self.control)
    }

    pub(crate) fn is_alive_for_reuse(&self) -> bool {
        if self.stopped {
            return false;
        }
        let inbox_ok = {
            let inbox = lock(&self.control.inbox);
            inbox.state == OpState::Idle && !inbox.closed && inbox.events.is_empty()
        };
        if !inbox_ok {
            return false;
        }
        matches!(lock(&self.control.process).try_wait(), Ok(None))
    }

    pub(crate) fn begin_operation(&self, generation: u64) -> bool {
        let mut inbox = lock(&self.control.inbox);
        if inbox.state != OpState::Idle || inbox.closed || !inbox.events.is_empty() {
            return false;
        }
        inbox.state = OpState::Running(generation);
        true
    }

    /// Returns `true` when the helper can safely go back into the idle slot.
    pub(crate) fn finish_operation_to_idle(&self, generation: u64) -> bool {
        let mut inbox = lock(&self.control.inbox);
        if inbox.state != OpState::Running(generation) || inbox.closed || !inbox.events.is_empty() {
            return false;
        }
        inbox.state = OpState::Idle;
        true
    }

    pub(crate) fn send_request(&mut self, request: &Request) -> io::Result<()> {
        let Some(stdin) = self.stdin.as_mut() else {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "local LLM helper stdin is closed",
            ));
        };
        write_request(stdin, request)
    }

    pub(crate) fn send_line(&mut self, json_line: &[u8]) -> io::Result<()> {
        let Some(stdin) = self.stdin.as_mut() else {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "local helper stdin is closed",
            ));
        };
        stdin.write_all(json_line)?;
        stdin.write_all(b"\n")?;
        stdin.flush()
    }

    pub(crate) fn recv_reply(&self, timeout: Duration) -> RecvOutcome {
        let deadline = Instant::now().checked_add(timeout);
        let mut inbox = lock(&self.control.inbox);
        loop {
            if inbox.state == OpState::Cancelled {
                return RecvOutcome::Cancelled;
            }
            if let Some(event) = inbox.events.pop_front() {
                return match event {
                    RawEvent::Reply(bytes) => RecvOutcome::Line(bytes),
                    RawEvent::Eof => RecvOutcome::Eof,
                    RawEvent::IoError(message) => RecvOutcome::IoError(message),
                };
            }
            if inbox.closed {
                return RecvOutcome::Eof;
            }
            inbox = match deadline {
                Some(deadline) => {
                    let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                        return RecvOutcome::TimedOut;
                    };
                    let (next, _) = self
                        .control
                        .wake
                        .wait_timeout(inbox, remaining)
                        .unwrap_or_else(PoisonError::into_inner);
                    next
                }
                None => self
                    .control
                    .wake
                    .wait(inbox)
                    .unwrap_or_else(PoisonError::into_inner),
            };
        }
    }

    /// Terminates and reaps the helper process, returning a diagnostic exit description.
    pub(crate) fn stop(&mut self) -> String {
        self.stopped = true;
        drop(self.stdin.take());
        let status = {
            let mut child = lock(&self.control.process);
            match child.try_wait() {
                Ok(Some(status)) => status.to_string(),
                _ => {
                    child.kill().ok();
                    child
                        .wait()
                        .map_or_else(|err| err.to_string(), |status| status.to_string())
                }
            }
        };
        if let Some(reader) = self.reader.take() {
            reader.join().ok();
        }
        if let Some(stderr_reader) = self.stderr_reader.take() {
            stderr_reader.join().ok();
        }
        status
    }
}

impl Drop for HelperProcess {
    fn drop(&mut self) {
        if !self.stopped {
            self.stop();
        }
    }
}

/// Without this, a console-less parent on Windows opens a console window per helper subprocess,
/// and closing that window would terminate the helper.
#[cfg(windows)]
fn without_console_window(command: &mut Command) {
    use std::os::windows::process::CommandExt;

    use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

    command.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
fn without_console_window(_command: &mut Command) {}

fn forward_stderr(stderr: ChildStderr, label: String) {
    let mut reader = BufReader::new(stderr);
    loop {
        match read_raw_line(&mut reader) {
            Ok(Some(line)) => {
                let text = String::from_utf8_lossy(&line);
                let trimmed = text.trim_end_matches(['\r', '\n']);
                if !trimmed.is_empty() {
                    log::warn!(target: "subprocess::llm_helper", "[{label}] {trimmed}");
                }
            }
            Ok(None) => break,
            Err(err) => {
                log::warn!(
                    target: "subprocess::llm_helper",
                    "[{label}] failed reading helper stderr: {err}"
                );
                break;
            }
        }
    }
}

fn read_stdout_loop(
    stdout: ChildStdout,
    reply_prefix: &str,
    label: &str,
    control: &ProcessControl,
) {
    let mut reader = BufReader::new(stdout);
    loop {
        match read_raw_line(&mut reader) {
            Ok(Some(line)) => {
                let (chatter, payload) = split_prefix(&line, reply_prefix);
                if !chatter.is_empty() {
                    let text = String::from_utf8_lossy(chatter);
                    let trimmed = text.trim_end_matches(['\r', '\n']);
                    if !trimmed.is_empty() {
                        log::debug!(target: "subprocess::llm_helper", "[{label}] {trimmed}");
                    }
                }
                if let Some(payload) = payload {
                    let mut inbox = lock(&control.inbox);
                    inbox.events.push_back(RawEvent::Reply(payload.to_vec()));
                    control.wake.notify_all();
                }
            }
            Ok(None) => {
                let mut inbox = lock(&control.inbox);
                inbox.closed = true;
                inbox.events.push_back(RawEvent::Eof);
                control.wake.notify_all();
                break;
            }
            Err(err) => {
                let mut inbox = lock(&control.inbox);
                inbox.closed = true;
                inbox.events.push_back(RawEvent::IoError(err.to_string()));
                control.wake.notify_all();
                break;
            }
        }
    }
}
