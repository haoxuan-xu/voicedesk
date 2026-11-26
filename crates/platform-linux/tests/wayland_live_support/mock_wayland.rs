#![cfg(target_os = "linux")]

//! Minimal mock Wayland compositor speaking `wl_display`, `wl_registry`, `wl_seat`, and
//! optionally `ext_data_control_manager_v1` or `zwlr_data_control_manager_v1`.

use std::collections::HashMap;
use std::fs;
use std::io::{self, Write};
use std::os::fd::AsFd;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, channel, sync_channel};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use super::mock_wayland_wire::{
    ServerConn, encode, make_pipe, put_str, put_u32, read_fd_with_timeout, read_str, read_u32,
};

static NEXT_SOCK_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MockProtocol {
    ExtDataControl,
    WlrDataControl,
    None,
}

#[derive(Debug, Clone)]
pub struct ExternalClipEntry {
    pub mime: String,
    pub data: Vec<u8>,
}

pub struct StaleAndFreshRead {
    pub stale: Option<Vec<u8>>,
    pub fresh: Option<Vec<u8>>,
}

enum ServerCmd {
    ReadActiveSource {
        mime: String,
        reply: SyncSender<Option<Vec<u8>>>,
    },
    ReadActiveSourceAfterOpcodeZeroEvents {
        mime: String,
        reply: SyncSender<Option<Vec<u8>>>,
    },
    HoldSourceDeleteId {
        hold: bool,
        reply: SyncSender<()>,
    },
    ReadActiveSourceAfterStaleSend {
        mime: String,
        reply: SyncSender<Option<StaleAndFreshRead>>,
    },
    ReleaseHeldDeleteIds {
        reply: SyncSender<Vec<u32>>,
    },
    StealSelection {
        entries: Vec<ExternalClipEntry>,
        reply: SyncSender<()>,
    },
    ActiveOfferedMimes {
        reply: SyncSender<Vec<String>>,
    },
    Stop,
}

pub struct MockWaylandCompositor {
    socket_path: PathBuf,
    dir: PathBuf,
    cmd_tx: std::sync::mpsc::Sender<ServerCmd>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl MockWaylandCompositor {
    pub fn start(protocol: MockProtocol, initial_selection: Vec<ExternalClipEntry>) -> Self {
        let seq = NEXT_SOCK_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("voicedeck-mock-wl-{}-{seq}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let socket_path = dir.join("wayland-mock");
        let listener = UnixListener::bind(&socket_path).unwrap();
        listener.set_nonblocking(true).unwrap();

        let (cmd_tx, cmd_rx) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&stop);

        let thread = thread::spawn(move || {
            run_server(listener, protocol, initial_selection, cmd_rx, stop_flag);
        });

        Self {
            socket_path,
            dir,
            cmd_tx,
            stop,
            thread: Some(thread),
        }
    }

    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    pub fn read_active_source(&self, mime: &str) -> Option<Vec<u8>> {
        let (tx, rx) = sync_channel(1);
        self.cmd_tx
            .send(ServerCmd::ReadActiveSource {
                mime: mime.to_owned(),
                reply: tx,
            })
            .ok()?;
        rx.recv_timeout(Duration::from_secs(3)).ok()?
    }

    pub fn read_active_source_after_opcode_zero_events(&self, mime: &str) -> Option<Vec<u8>> {
        let (tx, rx) = sync_channel(1);
        self.cmd_tx
            .send(ServerCmd::ReadActiveSourceAfterOpcodeZeroEvents {
                mime: mime.to_owned(),
                reply: tx,
            })
            .ok()?;
        rx.recv_timeout(Duration::from_secs(3)).ok()?
    }

    pub fn hold_source_delete_id(&self, hold: bool) {
        let (tx, rx) = sync_channel(1);
        let _ = self
            .cmd_tx
            .send(ServerCmd::HoldSourceDeleteId { hold, reply: tx });
        let _ = rx.recv_timeout(Duration::from_secs(3));
    }

    pub fn read_active_source_after_stale_send(&self, mime: &str) -> Option<StaleAndFreshRead> {
        let (tx, rx) = sync_channel(1);
        self.cmd_tx
            .send(ServerCmd::ReadActiveSourceAfterStaleSend {
                mime: mime.to_owned(),
                reply: tx,
            })
            .ok()?;
        rx.recv_timeout(Duration::from_secs(3)).ok()?
    }

    pub fn release_held_delete_ids(&self) -> Vec<u32> {
        let (tx, rx) = sync_channel(1);
        let _ = self
            .cmd_tx
            .send(ServerCmd::ReleaseHeldDeleteIds { reply: tx });
        rx.recv_timeout(Duration::from_secs(3)).unwrap_or_default()
    }

    pub fn steal_selection(&self, entries: Vec<ExternalClipEntry>) {
        let (tx, rx) = sync_channel(1);
        let _ = self
            .cmd_tx
            .send(ServerCmd::StealSelection { entries, reply: tx });
        let _ = rx.recv_timeout(Duration::from_secs(3));
    }

    pub fn active_offered_mimes(&self) -> Vec<String> {
        let (tx, rx) = sync_channel(1);
        let _ = self
            .cmd_tx
            .send(ServerCmd::ActiveOfferedMimes { reply: tx });
        rx.recv_timeout(Duration::from_secs(3)).unwrap_or_default()
    }
}

impl Drop for MockWaylandCompositor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = self.cmd_tx.send(ServerCmd::Stop);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn send_external_offer(
    conn: &ServerConn,
    device_id: u32,
    next_offer_id: &mut u32,
    offers: &mut HashMap<u32, Vec<ExternalClipEntry>>,
    entries: Vec<ExternalClipEntry>,
) {
    if entries.is_empty() {
        let mut p = Vec::new();
        put_u32(&mut p, 0);
        let _ = conn.send(&encode(device_id, 1, &p), None);
        return;
    }
    let offer_id = *next_offer_id;
    *next_offer_id += 1;

    let mut p_new = Vec::new();
    put_u32(&mut p_new, offer_id);
    let _ = conn.send(&encode(device_id, 0, &p_new), None);

    for entry in &entries {
        let mut p_mime = Vec::new();
        put_str(&mut p_mime, &entry.mime);
        let _ = conn.send(&encode(offer_id, 0, &p_mime), None);
    }

    let mut p_sel = Vec::new();
    put_u32(&mut p_sel, offer_id);
    let _ = conn.send(&encode(device_id, 1, &p_sel), None);

    offers.insert(offer_id, entries);
}

fn run_server(
    listener: UnixListener,
    protocol: MockProtocol,
    initial_selection: Vec<ExternalClipEntry>,
    cmd_rx: Receiver<ServerCmd>,
    stop: Arc<AtomicBool>,
) {
    let stream = loop {
        if stop.load(Ordering::Acquire) {
            return;
        }
        match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(err) if err.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(5));
            }
            Err(_) => return,
        }
    };

    let mut conn = ServerConn::new(stream);
    let mut registry_id: Option<u32> = None;
    let mut seat_id: Option<u32> = None;
    let mut manager_id: Option<u32> = None;
    let mut device_id: Option<u32> = None;
    let mut sources: HashMap<u32, Vec<String>> = HashMap::new();
    let mut active_source: Option<u32> = None;
    let mut hold_delete_id = false;
    let mut held_deleted_sources: Vec<u32> = Vec::new();
    let mut next_offer_id: u32 = 0xFF00_0001;
    let mut offers: HashMap<u32, Vec<ExternalClipEntry>> = HashMap::new();
    let mut pending_initial = Some(initial_selection);

    while !stop.load(Ordering::Acquire) {
        if !conn.read_available().unwrap_or(false) {
            break;
        }
        while let Some((obj, op, payload)) = conn.pop() {
            let mut off = 0;
            if obj == 1 {
                match op {
                    0 => {
                        let cb_id = read_u32(&payload, &mut off).unwrap();
                        let mut p = Vec::new();
                        put_u32(&mut p, 0);
                        let _ = conn.send(&encode(cb_id, 0, &p), None);
                        let mut del = Vec::new();
                        put_u32(&mut del, cb_id);
                        let _ = conn.send(&encode(1, 1, &del), None);
                    }
                    1 => {
                        let reg = read_u32(&payload, &mut off).unwrap();
                        registry_id = Some(reg);
                        let mut seat = Vec::new();
                        put_u32(&mut seat, 1);
                        put_str(&mut seat, "wl_seat");
                        put_u32(&mut seat, 5);
                        let _ = conn.send(&encode(reg, 0, &seat), None);

                        let mgr_iface = match protocol {
                            MockProtocol::ExtDataControl => Some("ext_data_control_manager_v1"),
                            MockProtocol::WlrDataControl => Some("zwlr_data_control_manager_v1"),
                            MockProtocol::None => None,
                        };
                        if let Some(iface) = mgr_iface {
                            let mut mgr = Vec::new();
                            put_u32(&mut mgr, 2);
                            put_str(&mut mgr, iface);
                            put_u32(&mut mgr, 1);
                            let _ = conn.send(&encode(reg, 0, &mgr), None);
                        }
                    }
                    _ => {}
                }
            } else if Some(obj) == registry_id && op == 0 {
                let _name = read_u32(&payload, &mut off).unwrap();
                let iface = read_str(&payload, &mut off).unwrap();
                let _ver = read_u32(&payload, &mut off).unwrap();
                let new_id = read_u32(&payload, &mut off).unwrap();
                if iface == "wl_seat" {
                    seat_id = Some(new_id);
                } else if iface == "ext_data_control_manager_v1"
                    || iface == "zwlr_data_control_manager_v1"
                {
                    manager_id = Some(new_id);
                }
            } else if Some(obj) == manager_id {
                match op {
                    0 => {
                        let src_id = read_u32(&payload, &mut off).unwrap();
                        sources.insert(src_id, Vec::new());
                    }
                    1 => {
                        let dev_id = read_u32(&payload, &mut off).unwrap();
                        device_id = Some(dev_id);
                        if let Some(init) = pending_initial.take() {
                            send_external_offer(
                                &conn,
                                dev_id,
                                &mut next_offer_id,
                                &mut offers,
                                init,
                            );
                        }
                    }
                    _ => {}
                }
            } else if Some(obj) == device_id && op == 0 {
                let src_id = read_u32(&payload, &mut off).unwrap();
                if let Some(prev) = active_source.take()
                    && prev != src_id
                {
                    let _ = conn.send(&encode(prev, 1, &[]), None);
                }
                active_source = (src_id != 0).then_some(src_id);
            } else if let Some(mimes) = sources.get_mut(&obj) {
                match op {
                    0 => {
                        if let Some(mime) = read_str(&payload, &mut off) {
                            mimes.push(mime);
                        }
                    }
                    1 => {
                        sources.remove(&obj);
                        if active_source == Some(obj) {
                            active_source = None;
                        }
                        if hold_delete_id {
                            held_deleted_sources.push(obj);
                        } else {
                            let mut del = Vec::new();
                            put_u32(&mut del, obj);
                            let _ = conn.send(&encode(1, 1, &del), None);
                        }
                    }
                    _ => {}
                }
            } else if let Some(entries) = offers.get(&obj) {
                match op {
                    0 => {
                        let mime = read_str(&payload, &mut off).unwrap_or_default();
                        if let Some(fd) = conn.rx_fds.pop_front()
                            && let Some(entry) = entries.iter().find(|e| e.mime == mime)
                        {
                            let mut file = std::fs::File::from(fd);
                            let _ = file.write_all(&entry.data);
                        }
                    }
                    1 => {
                        offers.remove(&obj);
                    }
                    _ => {}
                }
            }
        }

        while let Ok(cmd) = cmd_rx.try_recv() {
            match cmd {
                ServerCmd::Stop => return,
                ServerCmd::ActiveOfferedMimes { reply } => {
                    let list = active_source
                        .and_then(|id| sources.get(&id))
                        .cloned()
                        .unwrap_or_default();
                    let _ = reply.send(list);
                }
                ServerCmd::ReadActiveSource { mime, reply } => {
                    let Some(src_id) = active_source else {
                        let _ = reply.send(None);
                        continue;
                    };
                    let (read_fd, write_fd) = make_pipe();
                    let mut p = Vec::new();
                    put_str(&mut p, &mime);
                    if conn
                        .send(&encode(src_id, 0, &p), Some(write_fd.as_fd()))
                        .is_err()
                    {
                        let _ = reply.send(None);
                        continue;
                    }
                    drop(write_fd);
                    let out = read_fd_with_timeout(read_fd, Duration::from_secs(2));
                    let _ = reply.send(out);
                }
                ServerCmd::ReadActiveSourceAfterOpcodeZeroEvents { mime, reply } => {
                    let (Some(src_id), Some(reg_id), Some(seat)) =
                        (active_source, registry_id, seat_id)
                    else {
                        let _ = reply.send(None);
                        continue;
                    };
                    let (read_fd, write_fd) = make_pipe();
                    let mut batch = Vec::new();
                    let mut global = Vec::new();
                    put_u32(&mut global, 99);
                    put_str(&mut global, "wl_output");
                    put_u32(&mut global, 4);
                    batch.extend_from_slice(&encode(reg_id, 0, &global));
                    let mut caps = Vec::new();
                    put_u32(&mut caps, 3);
                    batch.extend_from_slice(&encode(seat, 0, &caps));
                    let mut p = Vec::new();
                    put_str(&mut p, &mime);
                    batch.extend_from_slice(&encode(src_id, 0, &p));
                    if conn.send(&batch, Some(write_fd.as_fd())).is_err() {
                        let _ = reply.send(None);
                        continue;
                    }
                    drop(write_fd);
                    let out = read_fd_with_timeout(read_fd, Duration::from_secs(2));
                    let _ = reply.send(out);
                }
                ServerCmd::HoldSourceDeleteId { hold, reply } => {
                    hold_delete_id = hold;
                    let _ = reply.send(());
                }
                ServerCmd::ReadActiveSourceAfterStaleSend { mime, reply } => {
                    let (Some(stale_id), Some(src_id)) =
                        (held_deleted_sources.last().copied(), active_source)
                    else {
                        let _ = reply.send(None);
                        continue;
                    };
                    let (stale_read_fd, stale_write_fd) = make_pipe();
                    let (fresh_read_fd, fresh_write_fd) = make_pipe();
                    let mut batch = Vec::new();
                    let mut p = Vec::new();
                    put_str(&mut p, &mime);
                    batch.extend_from_slice(&encode(stale_id, 0, &p));
                    batch.extend_from_slice(&encode(src_id, 0, &p));
                    if conn
                        .send_with_fds(&batch, &[stale_write_fd.as_fd(), fresh_write_fd.as_fd()])
                        .is_err()
                    {
                        let _ = reply.send(None);
                        continue;
                    }
                    drop(stale_write_fd);
                    drop(fresh_write_fd);
                    let stale = read_fd_with_timeout(stale_read_fd, Duration::from_secs(2));
                    let fresh = read_fd_with_timeout(fresh_read_fd, Duration::from_secs(2));
                    let _ = reply.send(Some(StaleAndFreshRead { stale, fresh }));
                }
                ServerCmd::ReleaseHeldDeleteIds { reply } => {
                    let released = std::mem::take(&mut held_deleted_sources);
                    for id in &released {
                        let mut del = Vec::new();
                        put_u32(&mut del, *id);
                        let _ = conn.send(&encode(1, 1, &del), None);
                    }
                    let _ = reply.send(released);
                }
                ServerCmd::StealSelection { entries, reply } => {
                    if let Some(prev) = active_source.take() {
                        let _ = conn.send(&encode(prev, 1, &[]), None);
                    }
                    if let Some(dev_id) = device_id {
                        send_external_offer(
                            &conn,
                            dev_id,
                            &mut next_offer_id,
                            &mut offers,
                            entries,
                        );
                    }
                    let _ = reply.send(());
                }
            }
        }

        thread::sleep(Duration::from_millis(2));
    }
}
