#![cfg(target_os = "linux")]

//! Low-level wire framing and Unix socket FD transport for the mock Wayland server.

use std::collections::VecDeque;
use std::io;
use std::mem::{size_of, zeroed};
use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;
use std::ptr;
use std::time::{Duration, Instant};

pub struct ServerConn {
    stream: UnixStream,
    rx_bytes: Vec<u8>,
    pub rx_fds: VecDeque<OwnedFd>,
}

impl ServerConn {
    pub fn new(stream: UnixStream) -> Self {
        stream.set_nonblocking(true).unwrap();
        Self {
            stream,
            rx_bytes: Vec::new(),
            rx_fds: VecDeque::new(),
        }
    }

    pub fn send(&self, bytes: &[u8], fd: Option<BorrowedFd<'_>>) -> io::Result<()> {
        match fd {
            Some(fd) => self.send_with_fds(bytes, &[fd]),
            None => self.send_with_fds(bytes, &[]),
        }
    }

    pub fn send_with_fds(&self, bytes: &[u8], fds: &[BorrowedFd<'_>]) -> io::Result<()> {
        let mut iov = libc::iovec {
            iov_base: bytes.as_ptr() as *mut libc::c_void,
            iov_len: bytes.len(),
        };
        let mut msg: libc::msghdr = unsafe { zeroed() };
        msg.msg_iov = &mut iov;
        msg.msg_iovlen = 1;
        let mut cmsg_buf: Vec<usize> = Vec::new();
        if !fds.is_empty() {
            let payload_len = fds.len() * size_of::<RawFd>();
            let space = unsafe { libc::CMSG_SPACE(payload_len as _) } as usize;
            cmsg_buf.resize(space.div_ceil(size_of::<usize>()), 0);
            msg.msg_control = cmsg_buf.as_mut_ptr().cast();
            msg.msg_controllen = space as _;
            let cmsg = unsafe { libc::CMSG_FIRSTHDR(&msg) };
            unsafe {
                (*cmsg).cmsg_level = libc::SOL_SOCKET;
                (*cmsg).cmsg_type = libc::SCM_RIGHTS;
                (*cmsg).cmsg_len = libc::CMSG_LEN(payload_len as _) as _;
                let dst = libc::CMSG_DATA(cmsg);
                for (index, fd) in fds.iter().enumerate() {
                    let raw = fd.as_raw_fd();
                    ptr::copy_nonoverlapping(
                        (&raw as *const RawFd).cast::<u8>(),
                        dst.add(index * size_of::<RawFd>()),
                        size_of::<RawFd>(),
                    );
                }
            }
        }
        let rc = unsafe { libc::sendmsg(self.stream.as_raw_fd(), &msg, libc::MSG_NOSIGNAL) };
        if rc < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    pub fn read_available(&mut self) -> io::Result<bool> {
        let mut buf = vec![0u8; 4096];
        let mut cmsg_buf = vec![0usize; 512];
        loop {
            let mut iov = libc::iovec {
                iov_base: buf.as_mut_ptr().cast(),
                iov_len: buf.len(),
            };
            let mut msg: libc::msghdr = unsafe { zeroed() };
            msg.msg_iov = &mut iov;
            msg.msg_iovlen = 1;
            msg.msg_control = cmsg_buf.as_mut_ptr().cast();
            msg.msg_controllen = std::mem::size_of_val(cmsg_buf.as_slice()) as _;

            let rc = unsafe {
                libc::recvmsg(
                    self.stream.as_raw_fd(),
                    &mut msg,
                    libc::MSG_CMSG_CLOEXEC | libc::MSG_DONTWAIT,
                )
            };
            if rc == 0 {
                return Ok(false);
            }
            if rc < 0 {
                let err = io::Error::last_os_error();
                if err.kind() == io::ErrorKind::WouldBlock {
                    return Ok(true);
                }
                if err.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(err);
            }
            self.rx_bytes.extend_from_slice(&buf[..rc as usize]);
            let header_len = unsafe { libc::CMSG_LEN(0) } as usize;
            let mut cmsg = unsafe { libc::CMSG_FIRSTHDR(&msg) };
            while !cmsg.is_null() {
                let (level, kind, len) = unsafe {
                    (
                        (*cmsg).cmsg_level,
                        (*cmsg).cmsg_type,
                        (*cmsg).cmsg_len as usize,
                    )
                };
                if level == libc::SOL_SOCKET && kind == libc::SCM_RIGHTS && len >= header_len {
                    let count = (len - header_len) / size_of::<RawFd>();
                    let base = unsafe { libc::CMSG_DATA(cmsg) };
                    for i in 0..count {
                        let raw: RawFd =
                            unsafe { ptr::read_unaligned(base.add(i * size_of::<RawFd>()).cast()) };
                        if raw >= 0 {
                            self.rx_fds.push_back(unsafe { OwnedFd::from_raw_fd(raw) });
                        }
                    }
                }
                cmsg = unsafe { libc::CMSG_NXTHDR(&msg, cmsg) };
            }
        }
    }

    pub fn pop(&mut self) -> Option<(u32, u16, Vec<u8>)> {
        if self.rx_bytes.len() < 8 {
            return None;
        }
        let obj = u32::from_ne_bytes(self.rx_bytes[..4].try_into().unwrap());
        let w1 = u32::from_ne_bytes(self.rx_bytes[4..8].try_into().unwrap());
        let size = (w1 >> 16) as usize;
        let op = (w1 & 0xFFFF) as u16;
        if size < 8 || self.rx_bytes.len() < size {
            return None;
        }
        let payload = self.rx_bytes[8..size].to_vec();
        self.rx_bytes.drain(..size);
        Some((obj, op, payload))
    }
}

pub fn encode(object_id: u32, opcode: u16, payload: &[u8]) -> Vec<u8> {
    let size = (8 + payload.len()) as u32;
    let mut out = Vec::with_capacity(size as usize);
    out.extend_from_slice(&object_id.to_ne_bytes());
    out.extend_from_slice(&((size << 16) | u32::from(opcode)).to_ne_bytes());
    out.extend_from_slice(payload);
    out
}

pub fn put_u32(buf: &mut Vec<u8>, v: u32) {
    buf.extend_from_slice(&v.to_ne_bytes());
}

pub fn put_str(buf: &mut Vec<u8>, s: &str) {
    let len = (s.len() + 1) as u32;
    put_u32(buf, len);
    buf.extend_from_slice(s.as_bytes());
    buf.push(0);
    let pad = ((len as usize + 3) & !3) - len as usize;
    buf.resize(buf.len() + pad, 0);
}

pub fn read_u32(bytes: &[u8], off: &mut usize) -> Option<u32> {
    let slice = bytes.get(*off..*off + 4)?;
    *off += 4;
    Some(u32::from_ne_bytes(slice.try_into().unwrap()))
}

pub fn read_str(bytes: &[u8], off: &mut usize) -> Option<String> {
    let len = read_u32(bytes, off)? as usize;
    if len == 0 {
        return Some(String::new());
    }
    let raw = bytes.get(*off..*off + len)?;
    *off += (len + 3) & !3;
    Some(String::from_utf8_lossy(raw.strip_suffix(&[0]).unwrap_or(raw)).into_owned())
}

pub fn make_pipe() -> (OwnedFd, OwnedFd) {
    let mut fds = [0 as RawFd; 2];
    assert_eq!(
        unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK) },
        0
    );
    unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) }
}

pub fn read_fd_with_timeout(fd: OwnedFd, timeout: Duration) -> Option<Vec<u8>> {
    let deadline = Instant::now() + timeout;
    let mut out = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        let rc = unsafe { libc::read(fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
        if rc > 0 {
            out.extend_from_slice(&buf[..rc as usize]);
            continue;
        }
        if rc == 0 {
            return Some(out);
        }
        let err = io::Error::last_os_error();
        if err.kind() == io::ErrorKind::Interrupted {
            continue;
        }
        if err.kind() != io::ErrorKind::WouldBlock {
            return None;
        }
        let left = deadline.checked_duration_since(Instant::now())?;
        let mut pfd = libc::pollfd {
            fd: fd.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let prc = unsafe { libc::poll(&mut pfd, 1, left.as_millis().max(1) as libc::c_int) };
        if prc <= 0 {
            return None;
        }
    }
}
