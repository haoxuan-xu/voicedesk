//! Live X11 shortcut watcher built on XInput2 raw events (`XI_RawKeyPress`, `XI_RawKeyRelease`,
//! `XI_RawButtonPress`, `XI_RawButtonRelease`) and passive root-window grabs (`XGrabKey` /
//! `XGrabButton`).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use dictation_types::{AppError, AppResult};
use x11rb::connection::Connection;
use x11rb::errors::ConnectionError;
use x11rb::protocol::Event;
use x11rb::protocol::xinput;
use x11rb::protocol::xproto::{self, ConnectionExt as _};
use x11rb::rust_connection::RustConnection;

use crate::clock::now_ms;
use crate::config::X11Tuning;
use crate::x11::connection::{
    connect_x11, create_wake_window, enable_detectable_autorepeat, require_xinput2,
    select_raw_events, send_wake,
};
use crate::x11::grabs::{GrabPlan, ModifierMap};
use crate::x11::hotkeys::Shared;
use crate::x11::input::{InputEvent, InputKind};
use crate::x11::key_state::{X11KeyState, query_xtest_keyboard_ids};
use crate::x11::keys::{X11Button, X11Keycode};
use crate::x11::x11_grabs::{
    GrabSyncError, read_modifier_map, sync_grabs, sync_grabs_best_effort, ungrab_all,
};

pub(crate) use crate::x11::connection::probe_display;

enum SyncCommand {
    RefreshGrabs(mpsc::Sender<AppResult<()>>),
}

/// Thread-safe handle used by `register`, `unregister` and `clear` to wake the watcher thread
/// and wait for passive grabs to synchronize with the X server.
#[derive(Clone)]
pub(crate) struct WatcherSync {
    conn: Arc<RustConnection>,
    wake_window: xproto::Window,
    commands: mpsc::Sender<SyncCommand>,
    sync_timeout: Duration,
}

impl WatcherSync {
    pub(crate) fn sync_grabs(&self) -> AppResult<()> {
        let (ack_tx, ack_rx) = mpsc::channel();
        if self
            .commands
            .send(SyncCommand::RefreshGrabs(ack_tx))
            .is_err()
        {
            return Ok(());
        }
        if send_wake(&self.conn, self.wake_window).is_err() {
            return Ok(());
        }
        match ack_rx.recv_timeout(self.sync_timeout) {
            Ok(result) => result,
            Err(mpsc::RecvTimeoutError::Disconnected) => Ok(()),
            Err(mpsc::RecvTimeoutError::Timeout) => Err(AppError::timeout(
                "timed out waiting for X11 to synchronize shortcut grabs",
            )),
        }
    }
}

/// Live X11 event-loop handle. Dropping it signals the watcher thread to stop, ungrab all
/// passive grabs and close its X11 connection.
pub(crate) struct X11Watcher {
    stop: Arc<AtomicBool>,
    conn: Arc<RustConnection>,
    wake_window: xproto::Window,
    thread: Option<JoinHandle<()>>,
}

struct Started {
    conn: Arc<RustConnection>,
    wake_window: xproto::Window,
    conflict: Option<AppError>,
}

impl X11Watcher {
    pub(crate) fn start(
        shared: Arc<Shared>,
        display: Option<String>,
        tuning: X11Tuning,
    ) -> AppResult<(Self, WatcherSync, Option<AppError>)> {
        let stop = Arc::new(AtomicBool::new(false));
        let (started_tx, started_rx) = mpsc::channel();
        let (command_tx, command_rx) = mpsc::channel();
        let thread_stop = Arc::clone(&stop);
        let thread = thread::Builder::new()
            .name("x11-shortcut-watcher".to_owned())
            .spawn(move || run(shared, display, thread_stop, command_rx, started_tx))
            .map_err(|err| {
                AppError::hotkey(format!("could not start X11 shortcut watcher: {err}"))
            })?;

        let timeout = Duration::from_millis(tuning.start_timeout_ms);
        match started_rx.recv_timeout(timeout) {
            Ok(Ok(started)) => {
                let sync = WatcherSync {
                    conn: Arc::clone(&started.conn),
                    wake_window: started.wake_window,
                    commands: command_tx,
                    sync_timeout: Duration::from_millis(tuning.grab_sync_timeout_ms),
                };
                let watcher = Self {
                    stop,
                    conn: started.conn,
                    wake_window: started.wake_window,
                    thread: Some(thread),
                };
                Ok((watcher, sync, started.conflict))
            }
            Ok(Err(err)) => {
                let _ = thread.join();
                Err(err)
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                stop.store(true, Ordering::Release);
                Err(AppError::timeout(
                    "timed out waiting for the X11 shortcut watcher to start",
                ))
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                let _ = thread.join();
                Err(AppError::hotkey(
                    "the X11 shortcut watcher stopped before it finished starting",
                ))
            }
        }
    }
}

impl Drop for X11Watcher {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = send_wake(&self.conn, self.wake_window);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Per-connection event-loop state. Tracks active passive grabs because XInput2 suppresses
/// `XI_Raw*` delivery to the grabbing client itself while its own core grab is active, delivering
/// core `Key*` / `Button*` events instead until the trigger key or button releases.
struct LoopState {
    conn: Arc<RustConnection>,
    root: xproto::Window,
    wake_window: xproto::Window,
    shared: Arc<Shared>,
    modifier_map: ModifierMap,
    xtest_keyboards: Vec<xinput::DeviceId>,
    active_grabs: GrabPlan,
    grabbed_key: Option<X11Keycode>,
    grabbed_button: Option<X11Button>,
    pending_event: Option<Event>,
}

impl LoopState {
    fn drain_commands(
        &mut self,
        commands: &mpsc::Receiver<SyncCommand>,
    ) -> Result<(), ConnectionError> {
        let mut acks = Vec::new();
        while let Ok(SyncCommand::RefreshGrabs(ack)) = commands.try_recv() {
            acks.push(ack);
        }
        if acks.is_empty() {
            return Ok(());
        }
        let desired = self.shared.grab_plan(&self.modifier_map);
        let result = match sync_grabs(&self.conn, self.root, &mut self.active_grabs, &desired) {
            Ok(()) => Ok(()),
            Err(GrabSyncError::Rejected(reason)) => Err(AppError::hotkey(reason)),
            Err(GrabSyncError::Connection(err)) => return Err(err),
        };
        for ack in acks {
            let _ = ack.send(result.clone());
        }
        Ok(())
    }

    fn handle_raw_key(&self, sourceid: xinput::DeviceId, input: InputEvent) {
        if !self.xtest_keyboards.is_empty() && !self.xtest_keyboards.contains(&sourceid) {
            self.shared.handle_unsuppressed(input);
        } else {
            self.shared.handle(input);
        }
    }

    fn handle_event(&mut self, event: Event) -> Result<(), ConnectionError> {
        match event {
            Event::ClientMessage(ev) if ev.window == self.wake_window => {}
            Event::XinputRawKeyPress(ev) => {
                if let Ok(keycode) = X11Keycode::try_from(ev.detail) {
                    let repeat =
                        u32::from(ev.flags) & u32::from(xinput::KeyEventFlags::KEY_REPEAT) != 0;
                    self.handle_raw_key(
                        ev.sourceid,
                        InputEvent::new(InputKind::KeyDown { keycode, repeat }, now_ms()),
                    );
                }
            }
            Event::XinputRawKeyRelease(ev) => {
                if u32::from(ev.flags) & u32::from(xinput::KeyEventFlags::KEY_REPEAT) != 0 {
                    return Ok(());
                }
                let Ok(keycode) = X11Keycode::try_from(ev.detail) else {
                    return Ok(());
                };
                match self.conn.poll_for_event()? {
                    Some(Event::XinputRawKeyPress(next))
                        if next.detail == ev.detail && next.time == ev.time =>
                    {
                        self.handle_raw_key(
                            next.sourceid,
                            InputEvent::new(
                                InputKind::KeyDown {
                                    keycode,
                                    repeat: true,
                                },
                                now_ms(),
                            ),
                        );
                    }
                    other => {
                        self.pending_event = other;
                        self.handle_raw_key(
                            ev.sourceid,
                            InputEvent::new(InputKind::KeyUp { keycode }, now_ms()),
                        );
                    }
                }
            }
            Event::XinputRawButtonPress(ev) => {
                if let Ok(button) = X11Button::try_from(ev.detail) {
                    self.shared
                        .handle(InputEvent::new(InputKind::ButtonDown { button }, now_ms()));
                }
            }
            Event::XinputRawButtonRelease(ev) => {
                if let Ok(button) = X11Button::try_from(ev.detail) {
                    self.shared
                        .handle(InputEvent::new(InputKind::ButtonUp { button }, now_ms()));
                }
            }
            Event::KeyPress(ev) => self.handle_core_key_press(ev)?,
            Event::KeyRelease(ev) => self.handle_core_key_release(ev)?,
            Event::ButtonPress(ev) => self.handle_core_button_press(ev)?,
            Event::ButtonRelease(ev) => {
                self.shared.handle(InputEvent::new(
                    InputKind::ButtonUp { button: ev.detail },
                    now_ms(),
                ));
                if self.grabbed_button == Some(ev.detail) {
                    self.grabbed_button = None;
                }
            }
            Event::MappingNotify(ev) if ev.request != xproto::Mapping::POINTER => {
                self.refresh_mapping()?;
            }
            Event::XkbMapNotify(_) | Event::XkbNewKeyboardNotify(_) => self.refresh_mapping()?,
            _ => {}
        }
        Ok(())
    }

    fn refresh_mapping(&mut self) -> Result<(), ConnectionError> {
        let Ok(updated) = read_modifier_map(&self.conn) else {
            return Ok(());
        };
        self.modifier_map = updated;
        let plans = self.shared.grab_plans_by_binding(&self.modifier_map);
        for (id, reason) in
            sync_grabs_best_effort(&self.conn, self.root, &mut self.active_grabs, &plans)?
        {
            log::warn!(
                "X11 shortcut '{id}' grab could not be refreshed after mapping change: {reason}"
            );
        }
        Ok(())
    }

    fn handle_core_key_press(&mut self, ev: xproto::KeyPressEvent) -> Result<(), ConnectionError> {
        if self.grabbed_key.is_none() {
            let allow = if self.shared.should_swallow_grabbed_key(ev.detail, now_ms()) {
                self.grabbed_key = Some(ev.detail);
                xproto::Allow::ASYNC_KEYBOARD
            } else {
                xproto::Allow::REPLAY_KEYBOARD
            };
            self.conn.allow_events(allow, ev.time)?;
            self.conn.flush()?;
        } else {
            let repeat = self.grabbed_key == Some(ev.detail);
            self.shared.handle(InputEvent::new(
                InputKind::KeyDown {
                    keycode: ev.detail,
                    repeat,
                },
                now_ms(),
            ));
        }
        Ok(())
    }

    fn handle_core_key_release(
        &mut self,
        ev: xproto::KeyReleaseEvent,
    ) -> Result<(), ConnectionError> {
        match self.conn.poll_for_event()? {
            Some(Event::KeyPress(next)) if next.detail == ev.detail && next.time == ev.time => {
                self.shared.handle(InputEvent::new(
                    InputKind::KeyDown {
                        keycode: ev.detail,
                        repeat: true,
                    },
                    now_ms(),
                ));
            }
            other => {
                self.pending_event = other;
                self.shared.handle(InputEvent::new(
                    InputKind::KeyUp { keycode: ev.detail },
                    now_ms(),
                ));
                if self.grabbed_key == Some(ev.detail) {
                    self.grabbed_key = None;
                }
            }
        }
        Ok(())
    }

    fn handle_core_button_press(
        &mut self,
        ev: xproto::ButtonPressEvent,
    ) -> Result<(), ConnectionError> {
        if self.grabbed_button.is_none() {
            let allow = if self.shared.should_swallow_grabbed_button(ev.detail) {
                self.grabbed_button = Some(ev.detail);
                xproto::Allow::ASYNC_POINTER
            } else {
                xproto::Allow::REPLAY_POINTER
            };
            self.conn.allow_events(allow, ev.time)?;
            self.conn.flush()?;
        } else {
            self.shared.handle(InputEvent::new(
                InputKind::ButtonDown { button: ev.detail },
                now_ms(),
            ));
        }
        Ok(())
    }

    fn cleanup(&self, disconnected: bool) {
        if disconnected {
            return;
        }
        ungrab_all(&self.conn, self.root, &self.active_grabs);
        let _ = self
            .conn
            .allow_events(xproto::Allow::ASYNC_BOTH, x11rb::CURRENT_TIME);
        let _ = self.conn.destroy_window(self.wake_window);
        let _ = self.conn.flush();
    }
}

fn run(
    shared: Arc<Shared>,
    display: Option<String>,
    stop: Arc<AtomicBool>,
    commands: mpsc::Receiver<SyncCommand>,
    started: mpsc::Sender<AppResult<Started>>,
) {
    let (mut state, conflict) = match initialize(Arc::clone(&shared), display.as_deref()) {
        Ok(ready) => ready,
        Err(err) => {
            let _ = started.send(Err(err));
            return;
        }
    };
    let ready = Started {
        conn: Arc::clone(&state.conn),
        wake_window: state.wake_window,
        conflict,
    };
    if started.send(Ok(ready)).is_err() {
        state.cleanup(false);
        shared.set_key_state(None);
        return;
    }

    let mut disconnected = false;
    while !stop.load(Ordering::Acquire) {
        if state.drain_commands(&commands).is_err() {
            disconnected = true;
            break;
        }
        if stop.load(Ordering::Acquire) {
            break;
        }
        let event = match state.pending_event.take() {
            Some(ev) => ev,
            None => match state.conn.wait_for_event() {
                Ok(ev) => ev,
                Err(_) => {
                    disconnected = true;
                    break;
                }
            },
        };
        if stop.load(Ordering::Acquire) {
            unfreeze_if_grabbed(&state.conn, &event);
            break;
        }
        if state.handle_event(event).is_err() {
            disconnected = true;
            break;
        }
    }

    shared.set_key_state(None);
    state.cleanup(disconnected);
    drop(commands);
    if !stop.load(Ordering::Acquire) {
        shared.watching_stopped(now_ms());
    }
}

fn initialize(
    shared: Arc<Shared>,
    display: Option<&str>,
) -> AppResult<(LoopState, Option<AppError>)> {
    let (conn, screen_num) = connect_x11(display)?;
    require_xinput2(&conn)?;
    let root = conn.setup().roots[screen_num].root;
    enable_detectable_autorepeat(&conn);

    let modifier_map = read_modifier_map(&conn).map_err(|err| {
        AppError::hotkey(format!(
            "could not read X11 keyboard modifier mapping: {err}"
        ))
    })?;
    let wake_window = create_wake_window(&conn, root)
        .map_err(|err| AppError::hotkey(format!("could not create X11 wakeup window: {err}")))?;
    if let Err(err) = select_raw_events(&conn, root) {
        let _ = conn.destroy_window(wake_window);
        let _ = conn.flush();
        return Err(AppError::hotkey(format!(
            "could not select XInput2 raw events: {err}"
        )));
    }

    let conn = Arc::new(conn);
    shared.set_key_state(Some(Box::new(X11KeyState::new(Arc::clone(&conn), root))));

    let mut active_grabs = GrabPlan::default();
    let plans = shared.grab_plans_by_binding(&modifier_map);
    let rejected =
        sync_grabs_best_effort(&conn, root, &mut active_grabs, &plans).map_err(|err| {
            ungrab_all(&conn, root, &active_grabs);
            shared.set_key_state(None);
            let _ = conn.destroy_window(wake_window);
            let _ = conn.flush();
            AppError::hotkey(format!("could not establish X11 shortcut grabs: {err}"))
        })?;
    let conflict = rejected.first().map(|(id, reason)| {
        let ids: Vec<_> = rejected.iter().map(|(id, _)| id.clone()).collect();
        shared.remove_bindings(&ids);
        AppError::hotkey(format!("shortcut '{id}' could not be grabbed: {reason}"))
    });

    let xtest_keyboards = query_xtest_keyboard_ids(&conn);
    let state = LoopState {
        conn,
        root,
        wake_window,
        shared,
        modifier_map,
        xtest_keyboards,
        active_grabs,
        grabbed_key: None,
        grabbed_button: None,
        pending_event: None,
    };
    Ok((state, conflict))
}

fn unfreeze_if_grabbed(conn: &RustConnection, event: &Event) {
    let replay = match event {
        Event::KeyPress(ev) => Some((xproto::Allow::REPLAY_KEYBOARD, ev.time)),
        Event::ButtonPress(ev) => Some((xproto::Allow::REPLAY_POINTER, ev.time)),
        _ => None,
    };
    if let Some((mode, time)) = replay {
        let _ = conn.allow_events(mode, time);
        let _ = conn.flush();
    }
}
