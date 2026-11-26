//! Background thread wrapper implementing [`Clipboard`] over a Wayland data-control connection.

use std::io;
use std::os::fd::{AsRawFd, OwnedFd};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, SyncSender, channel, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use dictation_types::{AppError, AppResult};

use crate::clipboard_contents::{ClipboardContents, ClipboardSnapshot};
use crate::config::InsertionTuning;
use crate::insertion_parts::{Clipboard, OwnershipToken, TextOffer};
use crate::wayland::data_control_client::ClientState;
use crate::wayland::data_control_handshake::handshake;
use crate::wayland::data_control_state::{OwnedWaylandSelection, WaylandClipboardSupport};
use crate::wayland::wire::{
    make_nonblocking_pipe, poll_timeout_ms, resolve_socket_path, try_write_pipe,
};

enum Command {
    Contents(SyncSender<AppResult<ClipboardSnapshot>>),
    WriteText {
        text: String,
        transient: bool,
        reply: SyncSender<AppResult<OwnershipToken>>,
    },
    OfferText {
        text: String,
        offer: Arc<TextOffer>,
        reply: SyncSender<AppResult<OwnershipToken>>,
    },
    Restore {
        contents: ClipboardContents,
        reply: SyncSender<AppResult<()>>,
    },
    RestoreIfOwned {
        token: OwnershipToken,
        contents: ClipboardContents,
        reply: SyncSender<AppResult<bool>>,
    },
    Shutdown,
}

/// [`Clipboard`] implementation running a dedicated Wayland data-control event loop.
pub(crate) struct WaylandDataControlClipboard {
    support: WaylandClipboardSupport,
    tx: Mutex<Option<Sender<Command>>>,
    wake_tx: OwnedFd,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl WaylandDataControlClipboard {
    /// Attempts to connect to the Wayland compositor and bind `ext_data_control_manager_v1`
    /// (preferred) or `zwlr_data_control_manager_v1`.
    ///
    /// Returns `Ok(None)` when the Wayland socket is absent or the compositor does not expose
    /// either data-control protocol.
    pub(crate) fn try_start(
        socket_override: Option<PathBuf>,
        tuning: Arc<Mutex<InsertionTuning>>,
        handshake_timeout: Duration,
    ) -> AppResult<Option<Self>> {
        let Some(socket_path) = resolve_socket_path(socket_override.as_deref()) else {
            return Ok(None);
        };
        let (wake_rx, wake_tx) = make_nonblocking_pipe().map_err(|err| {
            AppError::injection(format!(
                "could not create Wayland clipboard wake pipe: {err}"
            ))
        })?;
        let (cmd_tx, cmd_rx) = channel();
        let (ready_tx, ready_rx) = sync_channel::<Option<WaylandClipboardSupport>>(1);

        let start_timeout = Duration::from_millis(
            tuning
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clipboard_start_timeout_ms,
        )
        .max(handshake_timeout);

        let thread = thread::Builder::new()
            .name("linux-wayland-clipboard".to_owned())
            .spawn(move || {
                run_clipboard_thread(
                    socket_path,
                    tuning,
                    handshake_timeout,
                    wake_rx,
                    cmd_rx,
                    ready_tx,
                );
            })
            .map_err(|err| {
                AppError::injection(format!("could not start Wayland clipboard thread: {err}"))
            })?;

        match ready_rx.recv_timeout(start_timeout) {
            Ok(Some(support)) => Ok(Some(Self {
                support,
                tx: Mutex::new(Some(cmd_tx)),
                wake_tx,
                thread: Mutex::new(Some(thread)),
            })),
            Ok(None) => {
                let _ = thread.join();
                Ok(None)
            }
            Err(_) => {
                let _ = cmd_tx.send(Command::Shutdown);
                let _ = try_write_pipe(wake_tx.as_raw_fd(), &[1u8]);
                let _ = thread.join();
                Ok(None)
            }
        }
    }

    pub(crate) fn support(&self) -> WaylandClipboardSupport {
        self.support
    }

    fn send_command<T>(
        &self,
        build: impl FnOnce(SyncSender<AppResult<T>>) -> Command,
    ) -> AppResult<T> {
        let (reply_tx, reply_rx) = sync_channel(1);
        {
            let guard = self.tx.lock().unwrap_or_else(PoisonError::into_inner);
            let Some(sender) = guard.as_ref() else {
                return Err(AppError::injection(
                    "Wayland clipboard thread is no longer running",
                ));
            };
            sender.send(build(reply_tx)).map_err(|_| {
                AppError::injection("Wayland clipboard thread stopped unexpectedly")
            })?;
        }
        let _ = try_write_pipe(self.wake_tx.as_raw_fd(), &[1u8]);
        reply_rx
            .recv()
            .map_err(|_| AppError::injection("Wayland clipboard thread disconnected"))?
    }
}

impl Clipboard for WaylandDataControlClipboard {
    fn contents(&self) -> AppResult<ClipboardSnapshot> {
        self.send_command(Command::Contents)
    }

    fn write_text(&self, text: &str, transient: bool) -> AppResult<OwnershipToken> {
        let owned = text.to_owned();
        self.send_command(|reply| Command::WriteText {
            text: owned,
            transient,
            reply,
        })
    }

    fn offer_text(&self, text: &str, offer: &Arc<TextOffer>) -> AppResult<OwnershipToken> {
        let owned = text.to_owned();
        let offer = Arc::clone(offer);
        self.send_command(|reply| Command::OfferText {
            text: owned,
            offer,
            reply,
        })
    }

    fn restore(&self, contents: &ClipboardContents) -> AppResult<()> {
        let owned = contents.clone();
        self.send_command(|reply| Command::Restore {
            contents: owned,
            reply,
        })
    }

    fn restore_if_owned(
        &self,
        token: OwnershipToken,
        contents: &ClipboardContents,
    ) -> AppResult<bool> {
        let owned = contents.clone();
        self.send_command(|reply| Command::RestoreIfOwned {
            token,
            contents: owned,
            reply,
        })
    }
}

impl Drop for WaylandDataControlClipboard {
    fn drop(&mut self) {
        if let Some(sender) = self
            .tx
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            let _ = sender.send(Command::Shutdown);
            let _ = try_write_pipe(self.wake_tx.as_raw_fd(), &[1u8]);
        }
        if let Some(handle) = self
            .thread
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
            && handle.thread().id() != thread::current().id()
        {
            let _ = handle.join();
        }
    }
}

fn run_clipboard_thread(
    socket_path: PathBuf,
    tuning: Arc<Mutex<InsertionTuning>>,
    handshake_timeout: Duration,
    wake_rx: OwnedFd,
    cmd_rx: Receiver<Command>,
    ready_tx: SyncSender<Option<WaylandClipboardSupport>>,
) {
    let Some((mut state, support)) = handshake(&socket_path, tuning, handshake_timeout) else {
        let _ = ready_tx.send(None);
        return;
    };
    if ready_tx.send(Some(support)).is_err() {
        state.shutdown();
        return;
    }

    loop {
        if state.finished {
            break;
        }
        let mut fds = Vec::with_capacity(2 + state.pending_writes.len());
        fds.push(libc::pollfd {
            fd: state.socket_fd(),
            events: libc::POLLIN,
            revents: 0,
        });
        fds.push(libc::pollfd {
            fd: wake_rx.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        });
        let mut timeout_ms: libc::c_int = -1;
        let now = Instant::now();
        for pw in &state.pending_writes {
            fds.push(libc::pollfd {
                fd: pw.fd.as_raw_fd(),
                events: libc::POLLOUT,
                revents: 0,
            });
            let left = pw.deadline.saturating_duration_since(now);
            let left_ms = poll_timeout_ms(left);
            timeout_ms = if timeout_ms < 0 {
                left_ms
            } else {
                timeout_ms.min(left_ms)
            };
        }

        let rc = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as _, timeout_ms) };
        if rc < 0 {
            if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            break;
        }

        if fds[0].revents != 0 && state.drain_events().is_err() {
            break;
        }
        state.advance_pending_writes();

        if fds[1].revents != 0 {
            drain_wake_pipe(&wake_rx);
            while let Ok(cmd) = cmd_rx.try_recv() {
                if handle_command(&mut state, cmd) {
                    state.shutdown();
                    return;
                }
            }
        }
    }

    state.owned.notify_replaced();
    state.shutdown();
}

/// Executes one command; returns `true` when the thread should shut down.
fn handle_command(state: &mut ClientState, cmd: Command) -> bool {
    match cmd {
        Command::Shutdown => return true,
        Command::Contents(reply) => {
            let _ = reply.send(state.snapshot_clipboard());
        }
        Command::WriteText {
            text,
            transient,
            reply,
        } => {
            let token = state.next_ownership_token();
            let res = state
                .set_owned_selection(OwnedWaylandSelection::Text {
                    token,
                    text,
                    transient,
                    offer: None,
                })
                .map(|()| token);
            let _ = reply.send(res);
        }
        Command::OfferText { text, offer, reply } => {
            let token = state.next_ownership_token();
            let res = state
                .set_owned_selection(OwnedWaylandSelection::Text {
                    token,
                    text,
                    transient: true,
                    offer: Some(offer),
                })
                .map(|()| token);
            let _ = reply.send(res);
        }
        Command::Restore { contents, reply } => {
            let res = if contents.is_empty() {
                state.set_owned_selection(OwnedWaylandSelection::None)
            } else {
                let token = state.next_ownership_token();
                state.set_owned_selection(OwnedWaylandSelection::Restored { token, contents })
            };
            let _ = reply.send(res);
        }
        Command::RestoreIfOwned {
            token,
            contents,
            reply,
        } => {
            let res = state
                .drain_events()
                .map_err(|err| {
                    AppError::injection(format!("Wayland clipboard connection error: {err}"))
                })
                .and_then(|()| {
                    if !state.owns_token(token) {
                        return Ok(false);
                    }
                    let next = if contents.is_empty() {
                        OwnedWaylandSelection::None
                    } else {
                        let next_token = state.next_ownership_token();
                        OwnedWaylandSelection::Restored {
                            token: next_token,
                            contents,
                        }
                    };
                    state.set_owned_selection(next)?;
                    Ok(true)
                });
            let _ = reply.send(res);
        }
    }
    false
}

fn drain_wake_pipe(fd: &OwnedFd) {
    let mut byte = [0u8; 1];
    loop {
        let rc = unsafe { libc::read(fd.as_raw_fd(), byte.as_mut_ptr().cast(), byte.len()) };
        if rc <= 0 {
            break;
        }
    }
}
