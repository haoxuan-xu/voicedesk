//! Minimal pure-Rust Wayland wire protocol framing, Unix socket ancillary FD (`SCM_RIGHTS`)
//! transport, and non-blocking pipe helpers for background data-control clipboard access.

use std::collections::VecDeque;
use std::env;
use std::io;
use std::mem::{size_of, zeroed};
use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::ptr;
use std::time::{Duration, Instant};

/// Fixed object ID of the singleton `wl_display` object in the Wayland wire protocol.
pub(crate) const WL_DISPLAY_ID: u32 = 1;
/// Minimum object ID reserved for server-allocated Wayland objects (such as `data_offer`).
pub(crate) const SERVER_OBJECT_ID_MIN: u32 = 0xFF00_0000;
/// Byte length of every Wayland wire message header (object ID + length/opcode word).
const HEADER_BYTES: usize = 8;
/// Byte alignment and word width of Wayland wire arguments.
const WORD_BYTES: usize = 4;
/// Rounding mask for aligning byte lengths to 4-byte Wayland words.
const WORD_ALIGN_MASK: usize = 3;
/// Bit position of the message length inside the second 32-bit header word.
const SIZE_SHIFT: u32 = 16;
/// Bit mask extracting the 16-bit opcode from the second header word.
const OPCODE_MASK: u32 = 0xFFFF;

/// Resolves the Wayland display socket path from an explicit override or from `WAYLAND_DISPLAY`
/// and `XDG_RUNTIME_DIR` per the Wayland client connection rules.
pub(crate) fn resolve_socket_path(override_path: Option<&Path>) -> Option<PathBuf> {
    if let Some(path) = override_path {
        return (!path.as_os_str().is_empty()).then(|| path.to_path_buf());
    }
    let display = env::var_os("WAYLAND_DISPLAY")?;
    if display.is_empty() {
        return None;
    }
    let display_path = PathBuf::from(&display);
    if display_path.is_absolute() {
        return Some(display_path);
    }
    let runtime_dir = env::var_os("XDG_RUNTIME_DIR")?;
    if runtime_dir.is_empty() {
        return None;
    }
    Some(PathBuf::from(runtime_dir).join(display_path))
}

/// Allocates client-side Wayland object IDs (`2..0xFF00_0000`) and recycles IDs confirmed
/// deleted by `wl_display.delete_id`.
pub(crate) struct IdAllocator {
    next: u32,
    recycled: Vec<u32>,
}

impl IdAllocator {
    pub(crate) fn new() -> Self {
        Self {
            next: WL_DISPLAY_ID + 1,
            recycled: Vec::new(),
        }
    }

    pub(crate) fn alloc(&mut self) -> io::Result<u32> {
        if let Some(id) = self.recycled.pop() {
            return Ok(id);
        }
        if self.next >= SERVER_OBJECT_ID_MIN {
            return Err(io::Error::other("exhausted Wayland client object IDs"));
        }
        let id = self.next;
        self.next += 1;
        Ok(id)
    }

    pub(crate) fn recycle(&mut self, id: u32) {
        if id > WL_DISPLAY_ID && id < SERVER_OBJECT_ID_MIN {
            self.recycled.push(id);
        }
    }
}

/// Encodes one Wayland wire message in host byte order.
pub(crate) struct MessageBuilder {
    buf: Vec<u8>,
}

impl MessageBuilder {
    pub(crate) fn new() -> Self {
        Self {
            buf: vec![0u8; HEADER_BYTES],
        }
    }

    pub(crate) fn put_u32(&mut self, value: u32) -> &mut Self {
        self.buf.extend_from_slice(&value.to_ne_bytes());
        self
    }

    pub(crate) fn put_string(&mut self, text: &str) -> &mut Self {
        let with_nul = text.len() + 1;
        let len_u32 = u32::try_from(with_nul).expect("Wayland wire string fits in u32");
        self.put_u32(len_u32);
        self.buf.extend_from_slice(text.as_bytes());
        self.buf.push(0);
        let padded = (with_nul + WORD_ALIGN_MASK) & !WORD_ALIGN_MASK;
        self.buf.resize(self.buf.len() + (padded - with_nul), 0);
        self
    }

    pub(crate) fn finish(mut self, object_id: u32, opcode: u16) -> io::Result<Vec<u8>> {
        let size = u16::try_from(self.buf.len())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "Wayland message too long"))?;
        let word1 = (u32::from(size) << SIZE_SHIFT) | u32::from(opcode);
        self.buf[..WORD_BYTES].copy_from_slice(&object_id.to_ne_bytes());
        self.buf[WORD_BYTES..HEADER_BYTES].copy_from_slice(&word1.to_ne_bytes());
        Ok(self.buf)
    }
}

/// Decodes arguments from the payload of one Wayland wire event.
pub(crate) struct MessageReader<'a> {
    bytes: &'a [u8],
    offset: usize,
}

impl<'a> MessageReader<'a> {
    pub(crate) fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, offset: 0 }
    }

    pub(crate) fn read_u32(&mut self) -> Option<u32> {
        let end = self.offset.checked_add(WORD_BYTES)?;
        let slice = self.bytes.get(self.offset..end)?;
        self.offset = end;
        Some(u32::from_ne_bytes(slice.try_into().ok()?))
    }

    pub(crate) fn read_string(&mut self) -> Option<String> {
        let len = usize::try_from(self.read_u32()?).ok()?;
        if len == 0 {
            return Some(String::new());
        }
        let padded = len.checked_add(WORD_ALIGN_MASK)? & !WORD_ALIGN_MASK;
        let end = self.offset.checked_add(padded)?;
        let raw = self.bytes.get(self.offset..self.offset + len)?;
        self.offset = end;
        let body = raw.strip_suffix(&[0]).unwrap_or(raw);
        Some(String::from_utf8_lossy(body).into_owned())
    }
}

/// One decoded wire frame emitted by the Wayland compositor.
pub(crate) struct WireEvent {
    pub(crate) object_id: u32,
    pub(crate) opcode: u16,
    pub(crate) payload: Vec<u8>,
}

/// Non-blocking Wayland Unix socket framing both bytes and ancillary `SCM_RIGHTS` file descriptors.
pub(crate) struct WireSocket {
    stream: UnixStream,
    rx_bytes: Vec<u8>,
    rx_fds: VecDeque<OwnedFd>,
}

impl WireSocket {
    pub(crate) fn connect(path: &Path) -> io::Result<Self> {
        let stream = UnixStream::connect(path)?;
        stream.set_nonblocking(true)?;
        Ok(Self {
            stream,
            rx_bytes: Vec::new(),
            rx_fds: VecDeque::new(),
        })
    }

    pub(crate) fn raw_fd(&self) -> RawFd {
        self.stream.as_raw_fd()
    }

    pub(crate) fn take_fd(&mut self) -> Option<OwnedFd> {
        self.rx_fds.pop_front()
    }

    pub(crate) fn send_message(
        &self,
        bytes: &[u8],
        fd: Option<BorrowedFd<'_>>,
        timeout: Duration,
    ) -> io::Result<()> {
        let deadline = Instant::now() + timeout;
        let mut offset = 0;
        let mut pending_fd = fd;
        while offset < bytes.len() {
            match send_chunk(self.stream.as_raw_fd(), &bytes[offset..], pending_fd) {
                Ok(0) => {
                    return Err(io::Error::new(
                        io::ErrorKind::WriteZero,
                        "Wayland socket closed while sending",
                    ));
                }
                Ok(n) => {
                    offset += n;
                    pending_fd = None;
                }
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                    let Some(left) = deadline.checked_duration_since(Instant::now()) else {
                        return Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "Wayland socket write timed out",
                        ));
                    };
                    if !poll_single_fd(self.stream.as_raw_fd(), libc::POLLOUT, left)? {
                        return Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "Wayland socket write timed out",
                        ));
                    }
                }
                Err(err) => return Err(err),
            }
        }
        Ok(())
    }

    /// Reads all currently queued bytes and file descriptors from the non-blocking socket.
    pub(crate) fn read_available(&mut self) -> io::Result<()> {
        let mut data_buf = vec![0u8; libc::PIPE_BUF];
        let mut cmsg_buf = vec![0usize; libc::PIPE_BUF / size_of::<usize>()];
        loop {
            match recv_chunk(self.stream.as_raw_fd(), &mut data_buf, &mut cmsg_buf) {
                Ok((0, _)) => {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "Wayland compositor closed connection",
                    ));
                }
                Ok((n, fds)) => {
                    self.rx_bytes.extend_from_slice(&data_buf[..n]);
                    self.rx_fds.extend(fds);
                }
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                Err(err) if err.kind() == io::ErrorKind::WouldBlock => return Ok(()),
                Err(err) => return Err(err),
            }
        }
    }

    /// Pops the next complete wire event from the internal receive buffer, if available.
    pub(crate) fn pop_event(&mut self) -> io::Result<Option<WireEvent>> {
        if self.rx_bytes.len() < HEADER_BYTES {
            return Ok(None);
        }
        let object_id = u32::from_ne_bytes(self.rx_bytes[..WORD_BYTES].try_into().unwrap());
        let word1 = u32::from_ne_bytes(self.rx_bytes[WORD_BYTES..HEADER_BYTES].try_into().unwrap());
        let size = usize::try_from(word1 >> SIZE_SHIFT).unwrap_or(0);
        let opcode = (word1 & OPCODE_MASK) as u16;
        if size < HEADER_BYTES || !size.is_multiple_of(WORD_BYTES) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("malformed Wayland frame size {size}"),
            ));
        }
        if self.rx_bytes.len() < size {
            return Ok(None);
        }
        let payload = self.rx_bytes[HEADER_BYTES..size].to_vec();
        self.rx_bytes.drain(..size);
        Ok(Some(WireEvent {
            object_id,
            opcode,
            payload,
        }))
    }
}

fn send_chunk(sock: RawFd, data: &[u8], fd: Option<BorrowedFd<'_>>) -> io::Result<usize> {
    let mut iov = libc::iovec {
        iov_base: data.as_ptr() as *mut libc::c_void,
        iov_len: data.len(),
    };
    let mut msg: libc::msghdr = unsafe { zeroed() };
    msg.msg_iov = &mut iov;
    msg.msg_iovlen = 1;

    let mut cmsg_buf: Vec<usize> = Vec::new();
    if let Some(fd) = fd {
        let space = unsafe { libc::CMSG_SPACE(size_of::<RawFd>() as _) } as usize;
        cmsg_buf.resize(space.div_ceil(size_of::<usize>()), 0);
        msg.msg_control = cmsg_buf.as_mut_ptr().cast();
        msg.msg_controllen = space as _;
        let cmsg = unsafe { libc::CMSG_FIRSTHDR(&msg) };
        if cmsg.is_null() {
            return Err(io::Error::other("CMSG_FIRSTHDR returned null"));
        }
        unsafe {
            (*cmsg).cmsg_level = libc::SOL_SOCKET;
            (*cmsg).cmsg_type = libc::SCM_RIGHTS;
            (*cmsg).cmsg_len = libc::CMSG_LEN(size_of::<RawFd>() as _) as _;
            let raw = fd.as_raw_fd();
            ptr::copy_nonoverlapping(
                (&raw as *const RawFd).cast::<u8>(),
                libc::CMSG_DATA(cmsg),
                size_of::<RawFd>(),
            );
        }
    }

    let sent = unsafe { libc::sendmsg(sock, &msg, libc::MSG_NOSIGNAL | libc::MSG_DONTWAIT) };
    if sent < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(sent as usize)
    }
}

fn recv_chunk(
    sock: RawFd,
    data_buf: &mut [u8],
    cmsg_buf: &mut [usize],
) -> io::Result<(usize, Vec<OwnedFd>)> {
    let mut iov = libc::iovec {
        iov_base: data_buf.as_mut_ptr().cast(),
        iov_len: data_buf.len(),
    };
    let mut msg: libc::msghdr = unsafe { zeroed() };
    msg.msg_iov = &mut iov;
    msg.msg_iovlen = 1;
    msg.msg_control = cmsg_buf.as_mut_ptr().cast();
    msg.msg_controllen = std::mem::size_of_val(cmsg_buf) as _;

    let flags = libc::MSG_CMSG_CLOEXEC | libc::MSG_DONTWAIT;
    let received = unsafe { libc::recvmsg(sock, &mut msg, flags) };
    if received < 0 {
        return Err(io::Error::last_os_error());
    }

    let mut fds = Vec::new();
    let header_len = unsafe { libc::CMSG_LEN(0) } as usize;
    let mut cmsg = unsafe { libc::CMSG_FIRSTHDR(&msg) };
    while !cmsg.is_null() {
        let (level, kind, cmsg_len) = unsafe {
            (
                (*cmsg).cmsg_level,
                (*cmsg).cmsg_type,
                (*cmsg).cmsg_len as usize,
            )
        };
        if level == libc::SOL_SOCKET && kind == libc::SCM_RIGHTS && cmsg_len >= header_len {
            let count = (cmsg_len - header_len) / size_of::<RawFd>();
            let base = unsafe { libc::CMSG_DATA(cmsg) };
            for i in 0..count {
                let raw = unsafe { ptr::read_unaligned(base.add(i * size_of::<RawFd>()).cast()) };
                if raw >= 0 {
                    fds.push(unsafe { OwnedFd::from_raw_fd(raw) });
                }
            }
        }
        cmsg = unsafe { libc::CMSG_NXTHDR(&msg, cmsg) };
    }
    Ok((received as usize, fds))
}

/// Creates a non-blocking, close-on-exec pipe `(read_end, write_end)`.
pub(crate) fn make_nonblocking_pipe() -> io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0 as RawFd; 2];
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) })
}

/// Marks a received pipe file descriptor non-blocking before writing clipboard data to it.
pub(crate) fn set_nonblocking(fd: RawFd) -> io::Result<()> {
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 {
        return Err(io::Error::last_os_error());
    }
    if unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(crate) fn poll_timeout_ms(duration: Duration) -> libc::c_int {
    let ms = i32::try_from(duration.as_millis()).unwrap_or(i32::MAX);
    if ms == 0 && !duration.is_zero() {
        1
    } else {
        ms
    }
}

pub(crate) fn poll_single_fd(
    fd: RawFd,
    events: libc::c_short,
    timeout: Duration,
) -> io::Result<bool> {
    let mut pfd = libc::pollfd {
        fd,
        events,
        revents: 0,
    };
    loop {
        let rc = unsafe { libc::poll(&mut pfd, 1, poll_timeout_ms(timeout)) };
        if rc < 0 {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(err);
        }
        return Ok(rc > 0);
    }
}

/// Outcome of reading one MIME target payload from a `data_offer.receive` pipe.
pub(crate) enum PipeRead {
    Ok(Vec<u8>),
    TooLarge,
    Failed,
}

/// Drains `fd` up to `max_bytes` before `timeout` elapses.
pub(crate) fn read_pipe_bounded(fd: OwnedFd, max_bytes: usize, timeout: Duration) -> PipeRead {
    let deadline = Instant::now() + timeout;
    let mut out = Vec::new();
    let mut chunk = vec![0u8; libc::PIPE_BUF];
    loop {
        let rc = unsafe { libc::read(fd.as_raw_fd(), chunk.as_mut_ptr().cast(), chunk.len()) };
        if rc > 0 {
            let n = rc as usize;
            if out.len().saturating_add(n) > max_bytes {
                return PipeRead::TooLarge;
            }
            out.extend_from_slice(&chunk[..n]);
            continue;
        }
        if rc == 0 {
            return PipeRead::Ok(out);
        }
        let err = io::Error::last_os_error();
        if err.kind() == io::ErrorKind::Interrupted {
            continue;
        }
        if err.kind() != io::ErrorKind::WouldBlock {
            return PipeRead::Failed;
        }
        let Some(left) = deadline.checked_duration_since(Instant::now()) else {
            return PipeRead::Failed;
        };
        match poll_single_fd(fd.as_raw_fd(), libc::POLLIN, left) {
            Ok(true) => continue,
            Ok(false) | Err(_) => return PipeRead::Failed,
        }
    }
}

/// Attempts one non-blocking write on `fd`; returns bytes written or `None` when the pipe broke
/// or failed permanently.
pub(crate) fn try_write_pipe(fd: RawFd, bytes: &[u8]) -> Result<usize, bool> {
    let rc = unsafe { libc::write(fd, bytes.as_ptr().cast(), bytes.len()) };
    if rc >= 0 {
        return Ok(rc as usize);
    }
    let err = io::Error::last_os_error();
    match err.kind() {
        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted => Err(true),
        _ => Err(false),
    }
}
