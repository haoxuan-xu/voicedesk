use std::io::{BufReader, stdin};
use std::process::ExitCode;

fn main() -> ExitCode {
    close_inherited_fds();
    let served = engine_worker::reply_output()
        .map_err(|err| format!("replies cannot be sent: {err}"))
        .and_then(|output| {
            engine_worker::serve(
                &asr_local::built_in_backends(),
                BufReader::new(stdin()),
                output,
            )
            .map_err(|err| err.to_string())
        });
    match served {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("recognition worker: {err}");
            ExitCode::FAILURE
        }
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

    #[cfg(target_os = "linux")]
    let fd_dir = c"/proc/self/fd";
    #[cfg(not(target_os = "linux"))]
    let fd_dir = c"/dev/fd";

    if close_fds_from_dir(fd_dir, first_fd) {
        return;
    }
    close_fds_by_rlimit(first_fd);
}

/// Collects open descriptor numbers first and closes the directory stream before closing any
/// collected descriptor, so the directory's own descriptor is never closed prematurely and the
/// kernel descriptor table is not mutated while being enumerated.
#[cfg(unix)]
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

#[cfg(unix)]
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
