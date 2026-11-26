//! Background event-loop thread maintaining a `GlobalShortcuts` portal session.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{SyncSender, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use async_io::Async;
use dictation_types::{AppError, AppResult, ErrorKind};
use futures_lite::StreamExt;
use futures_lite::future::{block_on, or};
use zbus::{AsyncDrop, Connection, MessageStream};

use crate::clock::now_ms;
use crate::config::WaylandTuning;
use crate::wayland::hotkeys::Shared;
use crate::wayland::portal::{PortalEndpoint, close_session_best_effort};
use crate::wayland::portal_shortcuts::{
    bind_shortcuts, create_session, dispatch_shortcut_signal, subscribe_global_shortcuts,
    subscribe_session_closed,
};

enum Command {
    Rebind(SyncSender<AppResult<()>>),
    Stop,
}

#[derive(Clone)]
pub(crate) struct PortalSync {
    commands: Arc<Mutex<VecDeque<Command>>>,
    wake_tx: Arc<Mutex<UnixStream>>,
}

impl PortalSync {
    fn send(&self, command: Command) -> AppResult<()> {
        self.commands
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push_back(command);
        let mut wake = self.wake_tx.lock().unwrap_or_else(PoisonError::into_inner);
        let _ = wake.write(&[1u8]);
        Ok(())
    }

    pub(crate) fn rebind(&self, timeout: Duration) -> AppResult<()> {
        let (tx, rx) = sync_channel(1);
        self.send(Command::Rebind(tx))?;
        rx.recv_timeout(timeout).map_err(|_| {
            AppError::timeout("timed out waiting for Wayland shortcut session rebind")
        })?
    }

    fn stop(&self) {
        let _ = self.send(Command::Stop);
    }
}

pub(crate) struct PortalShortcutsWatcher {
    sync: PortalSync,
    thread: Option<JoinHandle<()>>,
}

impl PortalShortcutsWatcher {
    pub(crate) fn start(
        shared: Arc<Shared>,
        endpoint: PortalEndpoint,
        tuning: WaylandTuning,
    ) -> AppResult<(Self, PortalSync)> {
        let (wake_rx, wake_tx) = UnixStream::pair().map_err(|err| {
            AppError::hotkey(format!("could not create shortcut watcher pipe: {err}"))
        })?;
        wake_rx.set_nonblocking(true).map_err(|err| {
            AppError::hotkey(format!("could not configure shortcut watcher pipe: {err}"))
        })?;
        wake_tx.set_nonblocking(true).map_err(|err| {
            AppError::hotkey(format!("could not configure shortcut watcher pipe: {err}"))
        })?;

        let commands = Arc::new(Mutex::new(VecDeque::new()));
        let sync = PortalSync {
            commands: Arc::clone(&commands),
            wake_tx: Arc::new(Mutex::new(wake_tx)),
        };
        let (ready_tx, ready_rx) = sync_channel(1);

        let thread = thread::Builder::new()
            .name("linux-wayland-shortcuts".to_owned())
            .spawn(move || {
                block_on(run_watcher(
                    shared, endpoint, tuning, wake_rx, commands, ready_tx,
                ));
            })
            .map_err(|err| {
                AppError::hotkey(format!(
                    "could not start Wayland shortcut watcher thread: {err}"
                ))
            })?;

        let wait = Duration::from_millis(
            tuning
                .portal_connect_timeout_ms
                .saturating_add(tuning.portal_authorization_timeout_ms),
        );
        match ready_rx.recv_timeout(wait) {
            Ok(Ok(())) => Ok((
                Self {
                    sync: sync.clone(),
                    thread: Some(thread),
                },
                sync,
            )),
            Ok(Err(err)) => {
                let _ = thread.join();
                Err(err)
            }
            Err(_) => {
                sync.stop();
                let _ = thread.join();
                Err(AppError::timeout(
                    "timed out waiting for Wayland GlobalShortcuts portal session",
                ))
            }
        }
    }
}

impl Drop for PortalShortcutsWatcher {
    fn drop(&mut self) {
        self.sync.stop();
        if let Some(handle) = self.thread.take()
            && handle.thread().id() != thread::current().id()
        {
            let _ = handle.join();
        }
    }
}

struct ActiveSession {
    handle: String,
    closed_stream: MessageStream,
}

impl ActiveSession {
    async fn close(self, conn: &Connection, destination: &str, timeout: Duration) {
        self.closed_stream.async_drop().await;
        close_session_best_effort(conn, destination, &self.handle, timeout).await;
    }
}

async fn run_watcher(
    shared: Arc<Shared>,
    endpoint: PortalEndpoint,
    tuning: WaylandTuning,
    wake_rx: UnixStream,
    commands: Arc<Mutex<VecDeque<Command>>>,
    ready_tx: SyncSender<AppResult<()>>,
) {
    let connect_timeout = Duration::from_millis(tuning.portal_connect_timeout_ms);
    let auth_timeout = Duration::from_millis(tuning.portal_authorization_timeout_ms);

    let wake_async = match Async::new(wake_rx) {
        Ok(stream) => stream,
        Err(err) => {
            let _ = ready_tx.send(Err(AppError::hotkey(format!(
                "could not watch shortcut control pipe: {err}"
            ))));
            return;
        }
    };

    let conn = match endpoint.connect(ErrorKind::Hotkey).await {
        Ok(conn) => conn,
        Err(err) => {
            let _ = ready_tx.send(Err(err));
            return;
        }
    };

    let mut shortcut_stream = match subscribe_global_shortcuts(&conn).await {
        Ok(stream) => stream,
        Err(err) => {
            let _ = ready_tx.send(Err(err));
            return;
        }
    };

    let mut session = match open_and_bind(
        &conn,
        &endpoint.destination,
        &shared,
        connect_timeout,
        auth_timeout,
    )
    .await
    {
        Ok(session) => session,
        Err(err) => {
            shortcut_stream.async_drop().await;
            let _ = ready_tx.send(Err(err));
            return;
        }
    };

    if ready_tx.send(Ok(())).is_err() {
        session
            .close(&conn, &endpoint.destination, connect_timeout)
            .await;
        shortcut_stream.async_drop().await;
        return;
    }

    enum LoopEvent {
        Wake,
        Shortcut(Option<zbus::Result<zbus::Message>>),
        Closed(Option<zbus::Result<zbus::Message>>),
    }

    loop {
        let event = or(
            async {
                let _ = wake_async.readable().await;
                LoopEvent::Wake
            },
            or(
                async { LoopEvent::Shortcut(shortcut_stream.next().await) },
                async { LoopEvent::Closed(session.closed_stream.next().await) },
            ),
        )
        .await;

        match event {
            LoopEvent::Wake => {
                drain_pipe(wake_async.get_ref());
                let mut stop = false;
                let pending: Vec<Command> = commands
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .drain(..)
                    .collect();
                for cmd in pending {
                    match cmd {
                        Command::Stop => stop = true,
                        Command::Rebind(reply) => {
                            if stop {
                                let _ = reply.send(Ok(()));
                                continue;
                            }
                            session
                                .close(&conn, &endpoint.destination, connect_timeout)
                                .await;
                            match open_and_bind(
                                &conn,
                                &endpoint.destination,
                                &shared,
                                connect_timeout,
                                auth_timeout,
                            )
                            .await
                            {
                                Ok(next_session) => {
                                    session = next_session;
                                    let _ = reply.send(Ok(()));
                                }
                                Err(err) => {
                                    let _ = reply.send(Err(err));
                                    shortcut_stream.async_drop().await;
                                    shared.watching_stopped(now_ms());
                                    return;
                                }
                            }
                        }
                    }
                }
                if stop {
                    session
                        .close(&conn, &endpoint.destination, connect_timeout)
                        .await;
                    shortcut_stream.async_drop().await;
                    return;
                }
            }
            LoopEvent::Shortcut(Some(Ok(msg))) => {
                dispatch_shortcut_signal(&shared, &session.handle, &msg);
            }
            LoopEvent::Shortcut(Some(Err(_)) | None) => {
                session
                    .close(&conn, &endpoint.destination, connect_timeout)
                    .await;
                shortcut_stream.async_drop().await;
                shared.watching_stopped(now_ms());
                return;
            }
            LoopEvent::Closed(Some(Ok(msg))) => {
                if msg.header().path().map(|p| p.as_str()) == Some(session.handle.as_str()) {
                    session.closed_stream.async_drop().await;
                    shortcut_stream.async_drop().await;
                    shared.watching_stopped(now_ms());
                    return;
                }
            }
            LoopEvent::Closed(Some(Err(_)) | None) => {
                session
                    .close(&conn, &endpoint.destination, connect_timeout)
                    .await;
                shortcut_stream.async_drop().await;
                shared.watching_stopped(now_ms());
                return;
            }
        }
    }
}

fn drain_pipe(mut stream: &UnixStream) {
    let mut buf = [0u8; 1];
    loop {
        match stream.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
    }
}

async fn open_and_bind(
    conn: &Connection,
    destination: &str,
    shared: &Shared,
    connect_timeout: Duration,
    auth_timeout: Duration,
) -> AppResult<ActiveSession> {
    let session_handle = create_session(conn, destination, connect_timeout).await?;
    let closed_stream = match subscribe_session_closed(conn, &session_handle).await {
        Ok(stream) => stream,
        Err(err) => {
            close_session_best_effort(conn, destination, &session_handle, connect_timeout).await;
            return Err(err);
        }
    };

    let specs = shared.bind_specs();
    if !specs.is_empty() {
        match bind_shortcuts(conn, destination, &session_handle, &specs, auth_timeout).await {
            Ok(Some(updates)) => shared.handle_shortcuts_changed(&updates, now_ms()),
            Ok(None) => shared.mark_all_portal_active(),
            Err(err) => {
                closed_stream.async_drop().await;
                close_session_best_effort(conn, destination, &session_handle, connect_timeout)
                    .await;
                return Err(err);
            }
        }
    }

    Ok(ActiveSession {
        handle: session_handle,
        closed_stream,
    })
}
