use std::io::{BufRead, BufReader};
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use asr_local::RecognitionTuning;
use dictation_types::{AppError, AppResult, CancelToken};

use crate::command::WorkerCommand;
use crate::wire::{
    REPLY_MARK, Reply, Request, parse_bytes, read_raw_line, write_line, write_samples,
};

static SPAWN_LOCK: Mutex<()> = Mutex::new(());

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Owns a worker child process together with its background stderr forwarding thread.
pub(crate) struct WorkerProcess {
    child: Mutex<Child>,
    stderr_reader: Mutex<Option<JoinHandle<()>>>,
}

impl WorkerProcess {
    fn new(child: Child, stderr_reader: Option<JoinHandle<()>>) -> Self {
        Self {
            child: Mutex::new(child),
            stderr_reader: Mutex::new(stderr_reader),
        }
    }

    pub(crate) fn kill(&self) {
        lock(&self.child).kill().ok();
    }

    pub(crate) fn try_wait(&self) -> std::io::Result<Option<std::process::ExitStatus>> {
        lock(&self.child).try_wait()
    }
}

/// Returns how the worker ended and waits for its stderr forwarding thread to drain.
pub(crate) fn stop(process: &WorkerProcess) -> String {
    let status = {
        let mut child = lock(&process.child);
        child.kill().ok();
        child
            .wait()
            .map_or_else(|err| err.to_string(), |status| status.to_string())
    };
    if let Some(reader) = lock(&process.stderr_reader).take() {
        reader.join().ok();
    }
    status
}

pub(crate) struct Pipes {
    to_worker: ChildStdin,
    from_worker: BufReader<ChildStdout>,
}

impl Pipes {
    pub(crate) fn send(&mut self, request: &Request, samples: &[f32]) -> AppResult<()> {
        send_to(&mut self.to_worker, request, samples)
    }

    /// `None` when the worker is gone.
    pub(crate) fn reply(&mut self) -> AppResult<Option<Reply>> {
        next_reply(&mut self.from_worker)
    }

    pub(crate) fn into_parts(self) -> (ChildStdin, BufReader<ChildStdout>) {
        (self.to_worker, self.from_worker)
    }

    pub(crate) fn from_parts(to_worker: ChildStdin, from_worker: BufReader<ChildStdout>) -> Self {
        Self {
            to_worker,
            from_worker,
        }
    }
}

pub(crate) fn send_to(
    to_worker: &mut ChildStdin,
    request: &Request,
    samples: &[f32],
) -> AppResult<()> {
    write_line(to_worker, "", request)?;
    if samples.is_empty() {
        return Ok(());
    }
    write_samples(to_worker, samples)
}

/// Engine text on the same stream is forwarded to the log facade whatever its encoding; only what
/// follows the reply mark is parsed.
pub(crate) fn next_reply(input: &mut impl BufRead) -> AppResult<Option<Reply>> {
    while let Some(line) = read_raw_line(input)? {
        let (chatter, reply) = split_reply(&line);
        if !chatter.is_empty() {
            let text = String::from_utf8_lossy(chatter);
            let trimmed = text.trim_end_matches(['\r', '\n']);
            if !trimmed.is_empty() {
                log::debug!(target: "subprocess::worker", "{trimmed}");
            }
        }
        if let Some(reply) = reply {
            return parse_bytes(reply).map(Some);
        }
    }
    Ok(None)
}

fn forward_stderr(stderr: ChildStderr, label: String) {
    let mut reader = BufReader::new(stderr);
    loop {
        match read_raw_line(&mut reader) {
            Ok(Some(line)) => {
                let text = String::from_utf8_lossy(&line);
                let trimmed = text.trim_end_matches(['\r', '\n']);
                if !trimmed.is_empty() {
                    log::warn!(target: "subprocess::worker", "[{label}] {trimmed}");
                }
            }
            Ok(None) => break,
            Err(err) => {
                log::warn!(
                    target: "subprocess::worker",
                    "[{label}] failed reading worker stderr: {err}"
                );
                break;
            }
        }
    }
}

/// Engine text without a line end can come just before a reply.
fn split_reply(line: &[u8]) -> (&[u8], Option<&[u8]>) {
    let mark = REPLY_MARK.as_bytes();
    match line.windows(mark.len()).position(|part| part == mark) {
        Some(at) => (&line[..at], Some(&line[at + mark.len()..])),
        None => (line, None),
    }
}

pub(crate) struct Worker {
    pub(crate) process: Arc<WorkerProcess>,
    pub(crate) pipes: Pipes,
}

impl Worker {
    pub(crate) fn start(command: &WorkerCommand) -> AppResult<Self> {
        let mut launch = Command::new(&command.program);
        launch
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        without_console_window(&mut launch);
        let mut process = {
            let _spawn_guard = lock(&SPAWN_LOCK);
            launch.spawn()
        }
        .map_err(|err| {
            log::error!(
                target: "engine_worker",
                "Recognition worker '{}' could not be started: {err}",
                command.program.display()
            );
            AppError::asr(format!(
                "the recognition worker '{}' could not be started: {err}",
                command.program.display()
            ))
            .with_retryable(true)
        })?;
        if let Err(err) = end_with_this_program(&process) {
            let handle = WorkerProcess::new(process, None);
            stop(&handle);
            return Err(err);
        }
        let label = command
            .program
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| command.program.display().to_string());
        let stderr_reader = process.stderr.take().and_then(|stderr| {
            thread::Builder::new()
                .name("worker-stderr".to_owned())
                .spawn(move || forward_stderr(stderr, label))
                .map_err(|err| {
                    log::warn!(
                        target: "engine_worker",
                        "Could not start worker stderr reader thread: {err}"
                    );
                })
                .ok()
        });
        match (process.stdin.take(), process.stdout.take()) {
            (Some(to_worker), Some(from_worker)) => Ok(Self {
                process: Arc::new(WorkerProcess::new(process, stderr_reader)),
                pipes: Pipes {
                    to_worker,
                    from_worker: BufReader::new(from_worker),
                },
            }),
            _ => {
                let handle = WorkerProcess::new(process, stderr_reader);
                stop(&handle);
                Err(AppError::internal("the recognition worker has no pipes"))
            }
        }
    }
}

/// Without this, a console-less parent gets a console window per worker, and closing it
/// would end the worker.
#[cfg(windows)]
fn without_console_window(launch: &mut Command) {
    use std::os::windows::process::CommandExt;

    use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

    launch.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
fn without_console_window(_launch: &mut Command) {}

/// The worker joins a job that the system kills when this program's last handle to it closes.
/// Elsewhere the worker watches its parent itself (see `host`).
#[cfg(windows)]
fn end_with_this_program(process: &Child) -> AppResult<()> {
    use std::os::windows::io::AsRawHandle;
    use std::sync::OnceLock;

    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };

    /// Kept open for the life of this program.
    struct Job(windows_sys::Win32::Foundation::HANDLE);
    // SAFETY: a job handle may be used from any thread.
    unsafe impl Send for Job {}
    unsafe impl Sync for Job {}

    static JOB: OnceLock<Option<Job>> = OnceLock::new();
    let job = JOB.get_or_init(|| {
        // SAFETY: system calls with a valid, zeroed limit structure.
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return None;
            }
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let set = SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                u32::try_from(size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>()).unwrap_or(0),
            );
            (set != 0).then_some(Job(job))
        }
    });
    let Some(job) = job else {
        return Err(AppError::internal(
            "the system refused to set up ending recognition workers with this program",
        ));
    };
    // SAFETY: both handles are valid for the duration of the call.
    let assigned = unsafe { AssignProcessToJobObject(job.0, process.as_raw_handle().cast()) };
    if assigned == 0 {
        return Err(AppError::internal(format!(
            "the recognition worker could not be tied to this program: {}",
            std::io::Error::last_os_error()
        )));
    }
    Ok(())
}

#[cfg(not(windows))]
fn end_with_this_program(_process: &Child) -> AppResult<()> {
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum LoadEnded {
    Cancelled,
    TimedOut,
}

/// Does nothing if the worker was already ended for another reason.
fn end_for(
    why: LoadEnded,
    ended: &Arc<Mutex<Option<LoadEnded>>>,
    process: &Arc<WorkerProcess>,
) -> impl FnOnce() + Send + 'static {
    let (ended, process) = (Arc::clone(ended), Arc::clone(process));
    move || {
        let mut ended = lock(&ended);
        if ended.is_none() {
            *ended = Some(why);
            process.kill();
        }
    }
}

/// The worker is ended on cancel or load timeout; the second value says which, if either.
pub(crate) fn load_in(
    worker: &mut Worker,
    request: &Request,
    tuning: &RecognitionTuning,
    cancel: &CancelToken,
) -> (AppResult<Option<Reply>>, Option<LoadEnded>) {
    let ended = Arc::new(Mutex::new(None));
    let watch = cancel.on_cancel(end_for(LoadEnded::Cancelled, &ended, &worker.process));
    let time_out = end_for(LoadEnded::TimedOut, &ended, &worker.process);
    let limit = Duration::from_millis(tuning.load_timeout_ms);
    let answered = (Mutex::new(false), Condvar::new());
    let reply = thread::scope(|scope| {
        let answered = &answered;
        scope.spawn(move || {
            let (done, arrived) = answered;
            let (guard, waited) = arrived
                .wait_timeout_while(lock(done), limit, |done| !*done)
                .unwrap_or_else(PoisonError::into_inner);
            drop(guard);
            if waited.timed_out() {
                time_out();
            }
        });
        let reply = worker
            .pipes
            .send(request, &[])
            .and_then(|()| worker.pipes.reply());
        *lock(&answered.0) = true;
        answered.1.notify_all();
        reply
    });
    drop(watch);
    let why = *lock(&ended);
    (reply, why)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reply_is_found_anywhere_in_a_line() {
        let reply = format!("{REPLY_MARK}{{\"loaded\":true}}");
        let loaded = &b"{\"loaded\":true}"[..];
        assert_eq!(split_reply(reply.as_bytes()), (&b""[..], Some(loaded)));
        let glued = format!("no line end{reply}");
        assert_eq!(
            split_reply(glued.as_bytes()),
            (&b"no line end"[..], Some(loaded))
        );
        let chatter = &b"{\"text\":\"chatter\"}"[..];
        assert_eq!(split_reply(chatter), (chatter, None));
    }

    #[test]
    fn text_in_another_encoding_before_a_reply_is_passed_over() {
        let mut stream = b"Modell geladen: Gr\xf6\xdfe 12\r\n\x82\xa0\x82\xa2\n".to_vec();
        stream.extend_from_slice(b"\xe9t\xe9 ");
        stream.extend_from_slice(REPLY_MARK.as_bytes());
        stream.extend_from_slice(b"{\"text\":\"\xc3\xa9t\xc3\xa9\"}\r\n");
        let mut input = std::io::Cursor::new(stream);
        match next_reply(&mut input) {
            Ok(Some(Reply::Text(text))) => assert_eq!(text, "\u{e9}t\u{e9}"),
            Ok(_) => panic!("not the reply that was sent"),
            Err(err) => panic!("the reply was not read: {err}"),
        }
        assert!(
            next_reply(&mut input).unwrap().is_none(),
            "the stream ended"
        );
    }
}
