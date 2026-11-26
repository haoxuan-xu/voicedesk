//! Live X11 `CLIPBOARD` selection owner thread and command bridge implementing [`Clipboard`].

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use dictation_types::{AppError, AppResult};
use x11rb::connection::Connection;
use x11rb::errors::ConnectionError;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{self, ConnectionExt as _, Window};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

use crate::clipboard_contents::{ClipboardContents, ClipboardSnapshot};
use crate::config::InsertionTuning;
use crate::insertion_parts::{Clipboard, OwnershipToken, TextOffer};
use crate::x11::atoms::{AtomCache, ClipboardAtoms};
use crate::x11::clipboard_incr::{IncrSend, advance_incr_send};
use crate::x11::clipboard_read::{acquire_server_timestamp, snapshot_external_clipboard};
use crate::x11::clipboard_serve::{OwnedSelection, handle_selection_request, is_older_timestamp};
use crate::x11::connection::{connect_x11, create_input_only_window, send_wake};

fn x11_err(action: &str, err: impl std::fmt::Display) -> AppError {
    AppError::injection(format!("{action}: {err}"))
}

enum Command {
    ReadContents(mpsc::Sender<AppResult<ClipboardSnapshot>>),
    WriteText {
        text: String,
        transient: bool,
        reply: mpsc::Sender<AppResult<OwnershipToken>>,
    },
    OfferText {
        text: String,
        offer: Arc<TextOffer>,
        reply: mpsc::Sender<AppResult<OwnershipToken>>,
    },
    Restore {
        contents: ClipboardContents,
        reply: mpsc::Sender<AppResult<()>>,
    },
    RestoreIfOwned {
        token: OwnershipToken,
        contents: ClipboardContents,
        reply: mpsc::Sender<AppResult<bool>>,
    },
}

struct Started {
    conn: Arc<RustConnection>,
    window: Window,
}

/// X11 ICCCM `CLIPBOARD` client and selection owner running on its own `"x11-clipboard-owner"`
/// thread so selection requests are answered without blocking the caller or UI main thread.
pub(crate) struct X11Clipboard {
    stop: Arc<AtomicBool>,
    conn: Arc<RustConnection>,
    window: Window,
    commands: Mutex<Option<mpsc::Sender<Command>>>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl X11Clipboard {
    pub(crate) fn start(
        display: Option<String>,
        tuning: Arc<Mutex<InsertionTuning>>,
    ) -> AppResult<Self> {
        let start_timeout = Duration::from_millis(
            tuning
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clipboard_start_timeout_ms,
        );
        let stop = Arc::new(AtomicBool::new(false));
        let (started_tx, started_rx) = mpsc::channel();
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let thread_stop = Arc::clone(&stop);

        let thread = thread::Builder::new()
            .name("x11-clipboard-owner".to_owned())
            .spawn(move || run_owner(display, tuning, thread_stop, cmd_rx, started_tx))
            .map_err(|err| {
                AppError::injection(format!("could not start X11 clipboard thread: {err}"))
            })?;

        match started_rx.recv_timeout(start_timeout) {
            Ok(Ok(started)) => Ok(Self {
                stop,
                conn: started.conn,
                window: started.window,
                commands: Mutex::new(Some(cmd_tx)),
                thread: Mutex::new(Some(thread)),
            }),
            Ok(Err(err)) => {
                let _ = thread.join();
                Err(err)
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                stop.store(true, Ordering::Release);
                Err(AppError::timeout(
                    "timed out waiting for the X11 clipboard thread to start",
                ))
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                let _ = thread.join();
                Err(AppError::injection(
                    "the X11 clipboard thread stopped before initialization finished",
                ))
            }
        }
    }

    fn send_command<R>(
        &self,
        make: impl FnOnce(mpsc::Sender<AppResult<R>>) -> Command,
    ) -> AppResult<R> {
        let (tx, rx) = mpsc::channel();
        {
            let guard = self.commands.lock().unwrap_or_else(PoisonError::into_inner);
            let Some(sender) = guard.as_ref() else {
                return Err(AppError::injection("X11 clipboard thread is closed"));
            };
            sender
                .send(make(tx))
                .map_err(|_| AppError::injection("X11 clipboard thread is no longer running"))?;
        }
        let _ = send_wake(&self.conn, self.window);
        rx.recv()
            .map_err(|_| AppError::injection("X11 clipboard thread exited before replying"))?
    }
}

impl Drop for X11Clipboard {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.commands
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        let _ = send_wake(&self.conn, self.window);
        if let Some(handle) = self
            .thread
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            let _ = handle.join();
        }
    }
}

impl Clipboard for X11Clipboard {
    fn contents(&self) -> AppResult<ClipboardSnapshot> {
        self.send_command(Command::ReadContents)
    }

    fn write_text(&self, text: &str, transient: bool) -> AppResult<OwnershipToken> {
        let text = text.to_owned();
        self.send_command(|reply| Command::WriteText {
            text,
            transient,
            reply,
        })
    }

    fn offer_text(&self, text: &str, offer: &Arc<TextOffer>) -> AppResult<OwnershipToken> {
        let text = text.to_owned();
        let offer = Arc::clone(offer);
        self.send_command(|reply| Command::OfferText { text, offer, reply })
    }

    fn restore(&self, contents: &ClipboardContents) -> AppResult<()> {
        let contents = contents.clone();
        self.send_command(|reply| Command::Restore { contents, reply })
    }

    fn restore_if_owned(
        &self,
        token: OwnershipToken,
        contents: &ClipboardContents,
    ) -> AppResult<bool> {
        let contents = contents.clone();
        self.send_command(|reply| Command::RestoreIfOwned {
            token,
            contents,
            reply,
        })
    }
}

struct OwnerLoop {
    conn: Arc<RustConnection>,
    window: Window,
    atoms: ClipboardAtoms,
    atom_cache: AtomCache,
    tuning: Arc<Mutex<InsertionTuning>>,
    owned: OwnedSelection,
    next_token: u64,
    deferred: VecDeque<Event>,
    incr_sends: Vec<IncrSend>,
}

impl OwnerLoop {
    fn current_tuning(&self) -> InsertionTuning {
        self.tuning
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn take_ownership(&mut self, timeout: Duration) -> AppResult<xproto::Timestamp> {
        let ts = acquire_server_timestamp(
            &self.conn,
            self.window,
            self.atoms.timestamp_prop,
            &mut self.deferred,
            timeout,
        )?;
        self.conn
            .set_selection_owner(self.window, self.atoms.clipboard, ts)
            .map_err(|err| x11_err("X11 SetSelectionOwner failed", err))?;
        let owner = self
            .conn
            .get_selection_owner(self.atoms.clipboard)
            .map_err(|err| x11_err("X11 GetSelectionOwner failed", err))?
            .reply()
            .map_err(|err| x11_err("X11 GetSelectionOwner reply failed", err))?
            .owner;
        if owner != self.window {
            return Err(AppError::injection(
                "X11 server refused CLIPBOARD selection ownership",
            ));
        }
        Ok(ts)
    }

    fn release_ownership(&mut self, timeout: Duration) -> AppResult<()> {
        let ts = acquire_server_timestamp(
            &self.conn,
            self.window,
            self.atoms.timestamp_prop,
            &mut self.deferred,
            timeout,
        )?;
        self.conn
            .set_selection_owner(x11rb::NONE, self.atoms.clipboard, ts)
            .map_err(|err| x11_err("X11 SetSelectionOwner failed", err))?;
        self.conn
            .sync()
            .map_err(|err| x11_err("X11 sync failed", err))?;
        self.owned = OwnedSelection::None;
        Ok(())
    }

    fn handle_command(&mut self, cmd: Command) {
        match cmd {
            Command::ReadContents(reply) => {
                let _ = reply.send(self.read_contents());
            }
            Command::WriteText {
                text,
                transient,
                reply,
            } => {
                let res = self.set_text(text, transient, None);
                let _ = reply.send(res);
            }
            Command::OfferText { text, offer, reply } => {
                let res = self.set_text(text, true, Some(offer));
                let _ = reply.send(res);
            }
            Command::Restore { contents, reply } => {
                let res = self.restore_unconditional(contents);
                let _ = reply.send(res);
            }
            Command::RestoreIfOwned {
                token,
                contents,
                reply,
            } => {
                let res = self.restore_if_owned(token, contents);
                let _ = reply.send(res);
            }
        }
    }

    fn set_text(
        &mut self,
        text: String,
        transient: bool,
        offer: Option<Arc<TextOffer>>,
    ) -> AppResult<OwnershipToken> {
        let timeout = Duration::from_millis(self.current_tuning().clipboard_request_timeout_ms);
        self.owned.notify_replaced();
        let ts = self.take_ownership(timeout)?;
        self.next_token += 1;
        let token = OwnershipToken(self.next_token);
        self.owned = OwnedSelection::Text {
            token,
            timestamp: ts,
            text,
            transient,
            offer,
        };
        Ok(token)
    }

    fn restore_unconditional(&mut self, contents: ClipboardContents) -> AppResult<()> {
        let timeout = Duration::from_millis(self.current_tuning().clipboard_request_timeout_ms);
        self.owned.notify_replaced();
        if contents.is_empty() {
            return self.release_ownership(timeout);
        }
        let ts = self.take_ownership(timeout)?;
        self.next_token += 1;
        let token = OwnershipToken(self.next_token);
        self.owned = OwnedSelection::Restored {
            token,
            timestamp: ts,
            contents,
        };
        Ok(())
    }

    fn restore_if_owned(
        &mut self,
        expected: OwnershipToken,
        contents: ClipboardContents,
    ) -> AppResult<bool> {
        while let Ok(Some(ev)) = self.conn.poll_for_event() {
            self.deferred.push_back(ev);
        }
        self.drain_deferred();
        if self.owned.token() != Some(expected) {
            return Ok(false);
        }
        self.restore_unconditional(contents)?;
        Ok(true)
    }

    fn read_contents(&mut self) -> AppResult<ClipboardSnapshot> {
        let owner = self
            .conn
            .get_selection_owner(self.atoms.clipboard)
            .map_err(|err| x11_err("X11 GetSelectionOwner failed", err))?
            .reply()
            .map_err(|err| x11_err("X11 GetSelectionOwner reply failed", err))?
            .owner;
        if owner == x11rb::NONE {
            return Ok(ClipboardSnapshot::Contents(ClipboardContents::empty()));
        }
        if owner == self.window {
            return Ok(self.owned.snapshot_self());
        }
        let cfg = self.current_tuning();
        snapshot_external_clipboard(
            &self.conn,
            self.window,
            &self.atoms,
            &mut self.atom_cache,
            &cfg,
            &mut self.deferred,
        )
    }

    fn drain_deferred(&mut self) {
        while let Some(event) = self.deferred.pop_front() {
            let _ = self.handle_event(event);
        }
    }

    fn handle_event(&mut self, event: Event) -> Result<(), ConnectionError> {
        match event {
            Event::ClientMessage(ev) if ev.window == self.window => {}
            Event::SelectionClear(ev) => self.handle_selection_clear(ev),
            Event::SelectionRequest(ev) => handle_selection_request(
                &self.conn,
                &self.atoms,
                &mut self.atom_cache,
                &self.owned,
                &mut self.incr_sends,
                &ev,
            )?,
            Event::PropertyNotify(ev) => {
                let timeout =
                    Duration::from_millis(self.current_tuning().clipboard_incr_chunk_timeout_ms);
                advance_incr_send(&self.conn, &ev, &mut self.incr_sends, timeout)?;
            }
            _ => {}
        }
        Ok(())
    }

    fn handle_selection_clear(&mut self, ev: xproto::SelectionClearEvent) {
        if ev.selection != self.atoms.clipboard || ev.owner != self.window {
            return;
        }
        if let Some(owned_ts) = self.owned.timestamp()
            && ev.time != x11rb::CURRENT_TIME
            && is_older_timestamp(ev.time, owned_ts)
        {
            return;
        }
        self.owned.notify_replaced();
        self.owned = OwnedSelection::None;
    }
}

fn run_owner(
    display: Option<String>,
    tuning: Arc<Mutex<InsertionTuning>>,
    stop: Arc<AtomicBool>,
    commands: mpsc::Receiver<Command>,
    started: mpsc::Sender<AppResult<Started>>,
) {
    let (conn, screen_num) = match connect_x11(display.as_deref()) {
        Ok(pair) => pair,
        Err(err) => {
            let _ = started.send(Err(err));
            return;
        }
    };
    let root = conn.setup().roots[screen_num].root;
    let window = match create_input_only_window(&conn, root, xproto::EventMask::PROPERTY_CHANGE) {
        Ok(w) => w,
        Err(err) => {
            let _ = started.send(Err(x11_err("X11 clipboard window creation failed", err)));
            return;
        }
    };
    let atoms = match ClipboardAtoms::intern(&conn) {
        Ok(a) => a,
        Err(err) => {
            let _ = conn.destroy_window(window);
            let _ = conn.flush();
            let _ = started.send(Err(err));
            return;
        }
    };

    let conn = Arc::new(conn);
    if started
        .send(Ok(Started {
            conn: Arc::clone(&conn),
            window,
        }))
        .is_err()
    {
        let _ = conn.destroy_window(window);
        let _ = conn.flush();
        return;
    }

    let mut state = OwnerLoop {
        conn: Arc::clone(&conn),
        window,
        atoms,
        atom_cache: AtomCache::default(),
        tuning,
        owned: OwnedSelection::None,
        next_token: 0,
        deferred: VecDeque::new(),
        incr_sends: Vec::new(),
    };

    while !stop.load(Ordering::Acquire) {
        while let Ok(cmd) = commands.try_recv() {
            state.handle_command(cmd);
        }
        state.drain_deferred();
        if stop.load(Ordering::Acquire) {
            break;
        }
        match state.conn.wait_for_event() {
            Ok(event) => {
                if state.handle_event(event).is_err() {
                    break;
                }
            }
            Err(_) => break,
        }
    }

    state.owned.notify_replaced();
    let _ = conn.destroy_window(window);
    let _ = conn.flush();
}
