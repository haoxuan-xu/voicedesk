//! Local language-model helper subprocess backed by llama.cpp and speaking [`llm_local::wire`].

mod args;
mod model;
mod prefix_cache;
mod runner;
mod utf8;

use std::env;
use std::io::{self, Write};
use std::process::ExitCode;

use llm_local::wire::{
    ChunkReply, DoneReply, HelloReply, HelloRequest, PROTOCOL_VERSION, Reply, Request, WireError,
    read_raw_line, write_reply,
};
use serde_json::Value;

use crate::runner::{CompleteError, LlamaRunner, validation_error};

/// Exit code for invalid CLI arguments.
const EXIT_USAGE: u8 = 2;

fn main() -> ExitCode {
    close_inherited_fds();
    let config = match args::parse(env::args().skip(1)) {
        Ok(config) => config,
        Err(err) => {
            eprintln!("llama-cpp-llm: {err}");
            return ExitCode::from(EXIT_USAGE);
        }
    };

    let stdin = io::stdin();
    let mut input = stdin.lock();
    let stdout = io::stdout();
    let mut out = stdout.lock();
    let mut session = LlamaRunner::new(config);
    let mut handshaked = false;

    loop {
        let line = match read_raw_line(&mut input) {
            Ok(Some(line)) => line,
            Ok(None) => return ExitCode::SUCCESS,
            Err(err) => {
                eprintln!("llama-cpp-llm: failed reading request: {err}");
                return ExitCode::FAILURE;
            }
        };

        let request = match decode_request(&line) {
            Ok(request) => request,
            Err(err) => {
                if !send_reply(&mut out, &Reply::Error(validation_error(err))) {
                    return ExitCode::FAILURE;
                }
                continue;
            }
        };

        match request {
            Request::Hello(hello) => {
                if hello.protocol_version != PROTOCOL_VERSION {
                    let reply = Reply::Error(WireError {
                        kind: "unsupported".to_owned(),
                        message: format!(
                            "unsupported protocol version {}, expected {PROTOCOL_VERSION}",
                            hello.protocol_version
                        ),
                        retryable: Some(false),
                    });
                    if !send_reply(&mut out, &reply) {
                        return ExitCode::FAILURE;
                    }
                    continue;
                }
                handshaked = true;
                if !send_reply(
                    &mut out,
                    &Reply::Hello(HelloReply {
                        protocol_version: PROTOCOL_VERSION,
                    }),
                ) {
                    return ExitCode::FAILURE;
                }
            }
            Request::CheckAvailability(_) => {
                if !handshaked {
                    let reply = Reply::Error(validation_error(
                        "hello handshake is required before checkAvailability".to_owned(),
                    ));
                    if !send_reply(&mut out, &reply) {
                        return ExitCode::FAILURE;
                    }
                    continue;
                }
                let availability = session.check_availability();
                if !send_reply(&mut out, &Reply::Availability(availability)) {
                    return ExitCode::FAILURE;
                }
            }
            Request::Complete(complete_req) => {
                if !handshaked {
                    let reply = Reply::Error(validation_error(
                        "hello handshake is required before complete".to_owned(),
                    ));
                    if !send_reply(&mut out, &reply) {
                        return ExitCode::FAILURE;
                    }
                    continue;
                }

                let outcome = session.complete(&complete_req, &mut |delta| {
                    write_reply(
                        &mut out,
                        &Reply::Chunk(ChunkReply {
                            delta: delta.to_owned(),
                        }),
                    )
                });
                match outcome {
                    Ok(completed) => {
                        let done = DoneReply {
                            usage: Some(completed.usage),
                            truncated: completed.truncated.then_some(true),
                        };
                        if !send_reply(&mut out, &Reply::Done(done)) {
                            return ExitCode::FAILURE;
                        }
                    }
                    Err(CompleteError::Wire(wire_err)) => {
                        if !send_reply(&mut out, &Reply::Error(wire_err)) {
                            return ExitCode::FAILURE;
                        }
                    }
                    Err(CompleteError::Io(err)) => {
                        report_write_error(&err);
                        return ExitCode::FAILURE;
                    }
                }
            }
        }
    }
}

/// Decodes a request line while letting a future handshake version carrying extra fields reach
/// the protocol-version check instead of failing as an unknown-field validation error.
fn decode_request(line: &[u8]) -> Result<Request, String> {
    let value: Value =
        serde_json::from_slice(line).map_err(|err| format!("invalid request: {err}"))?;
    if value.get("type").and_then(Value::as_str) == Some("hello")
        && let Some(raw_version) = value.get("protocolVersion").and_then(Value::as_u64)
        && let Ok(version) = u32::try_from(raw_version)
        && version != PROTOCOL_VERSION
    {
        return Ok(Request::Hello(HelloRequest {
            protocol_version: version,
        }));
    }
    serde_json::from_value(value).map_err(|err| format!("invalid request: {err}"))
}

fn send_reply(out: &mut impl Write, reply: &Reply) -> bool {
    match write_reply(out, reply) {
        Ok(()) => true,
        Err(err) => {
            report_write_error(&err);
            false
        }
    }
}

fn report_write_error(err: &io::Error) {
    if err.kind() != io::ErrorKind::BrokenPipe {
        eprintln!("llama-cpp-llm: failed writing reply: {err}");
    }
}

/// Closes every inherited file descriptor above stderr before any other work runs.
///
/// On systems without atomic `pipe2(O_CLOEXEC)` (notably macOS), concurrent subprocess spawns in
/// the parent race between creating a pipe and marking it close-on-exec, so a newly spawned
/// subprocess can inherit a sibling's pipe write end; if this subprocess outlives the sibling, the
/// parent waits on that sibling's pipe EOF forever. Any non-close-on-exec descriptor opened by
/// native libraries has the same effect.
#[cfg(unix)]
fn close_inherited_fds() {
    let first_fd = libc::STDERR_FILENO + 1;

    #[cfg(target_os = "linux")]
    {
        let flags: libc::c_uint = 0;
        if let Ok(first) = libc::c_uint::try_from(first_fd) {
            // SAFETY: `close_range` closes every descriptor in `[first, UINT_MAX]` atomically
            if unsafe { libc::syscall(libc::SYS_close_range, first, libc::c_uint::MAX, flags) } == 0
            {
                return;
            }
        }
    }

    #[cfg(any(
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly",
    ))]
    {
        // SAFETY: closes every descriptor from `first_fd` upwards, leaving stdio intact.
        unsafe {
            libc::closefrom(first_fd);
        }
        return;
    }

    #[cfg(not(any(
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly",
    )))]
    {
        #[cfg(target_os = "linux")]
        let fd_dir = c"/proc/self/fd";
        #[cfg(not(target_os = "linux"))]
        let fd_dir = c"/dev/fd";

        if close_fds_from_dir(fd_dir, first_fd) {
            return;
        }
        close_fds_by_rlimit(first_fd);
    }
}

/// Collects open descriptor numbers first and closes the directory stream before closing any
/// collected descriptor, so the directory's own descriptor is never closed prematurely and the
/// kernel descriptor table is not mutated while being enumerated.
#[cfg(all(
    unix,
    not(any(
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly",
    ))
))]
fn close_fds_from_dir(path: &std::ffi::CStr, first_fd: libc::c_int) -> bool {
    // SAFETY: `path` is NUL-terminated; `dir` is closed before returning.
    let dir = unsafe { libc::opendir(path.as_ptr()) };
    if dir.is_null() {
        return false;
    }
    // SAFETY: `dir` is non-null.
    let dir_fd = unsafe { libc::dirfd(dir) };
    let mut fds = Vec::new();
    loop {
        // SAFETY: `dir` stays open until `closedir` below.
        let entry = unsafe { libc::readdir(dir) };
        if entry.is_null() {
            break;
        }
        // SAFETY: `entry` is non-null and `d_name` is NUL-terminated.
        let name = unsafe { std::ffi::CStr::from_ptr((*entry).d_name.as_ptr()) };
        if let Ok(text) = name.to_str()
            && let Ok(fd) = text.parse::<libc::c_int>()
            && fd >= first_fd
            && fd != dir_fd
        {
            fds.push(fd);
        }
    }
    // SAFETY: `dir` was opened above and is closed once.
    unsafe {
        libc::closedir(dir);
    }
    for fd in fds {
        // SAFETY: closing inherited descriptors above stderr; do not retry on `EINTR` because
        unsafe {
            libc::close(fd);
        }
    }
    true
}

#[cfg(all(
    unix,
    not(any(
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly",
    ))
))]
fn close_fds_by_rlimit(first_fd: libc::c_int) {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: writes into the local `rlimit` struct.
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } != 0 {
        return;
    }
    if limit.rlim_cur == libc::RLIM_INFINITY {
        return;
    }
    let upper = libc::c_int::try_from(limit.rlim_cur).unwrap_or(libc::c_int::MAX);
    for fd in first_fd..upper {
        // SAFETY: unused descriptors simply fail with `EBADF`.
        unsafe {
            libc::close(fd);
        }
    }
}

/// On Windows, handle inheritance is controlled by the spawning side via `CreateProcessW`. The
/// standard library does not pass `STARTUPINFOEXW` with `PROC_THREAD_ATTRIBUTE_HANDLE_LIST` by
/// default, but it serializes inheritable stdio creation, `CreateProcessW`, and closing the
/// parent's inheritable copies under a process-wide mutex, so concurrent `Command::spawn` calls
/// cannot leak pipes to one another. Closing arbitrary handles inside the child is unsafe because
/// the process handle table contains OS and runtime handles.
#[cfg(not(unix))]
fn close_inherited_fds() {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decode_request_allows_future_hello_fields_but_rejects_current_version_extras() {
        let future = decode_request(br#"{"type":"hello","protocolVersion":99,"future":true}"#)
            .expect("future hello should decode for version check");
        match future {
            Request::Hello(hello) => assert_ne!(hello.protocol_version, PROTOCOL_VERSION),
            other => panic!("expected hello, got {other:?}"),
        }

        let current_extra = decode_request(br#"{"type":"hello","protocolVersion":1,"extra":true}"#);
        assert!(current_extra.is_err());
    }
}
