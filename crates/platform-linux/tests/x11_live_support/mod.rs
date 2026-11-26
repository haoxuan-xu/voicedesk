#![cfg(target_os = "linux")]
#![allow(dead_code)]

mod text_window;
mod xvfb;

#[allow(unused_imports)]
pub use text_window::LiveTextWindow;
#[allow(unused_imports)]
pub use xvfb::{EphemeralXvfb, spawn_ephemeral_xvfb};

use std::collections::HashMap;
use std::env;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{self, Atom, AtomEnum, ConnectionExt as _, PropMode, Window};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

pub fn require_live_display() -> String {
    let enabled = env::var("VOICEDECK_X11_LIVE_TEST")
        .ok()
        .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
    assert!(
        enabled,
        "set VOICEDECK_X11_LIVE_TEST=1 when running ignored live X11 tests"
    );
    env::var("DISPLAY")
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
        .expect("DISPLAY must be set when running ignored live X11 tests")
}

/// Captures the full server `GetKeyboardMapping` table so tests can prove temporary typing
/// mappings are restored bit-for-bit.
pub fn snapshot_server_keymap(display: &str) -> (u8, Vec<u32>) {
    let (conn, _) = RustConnection::connect(Some(display)).unwrap();
    let min_kc = conn.setup().min_keycode;
    let max_kc = conn.setup().max_keycode;
    let count = max_kc - min_kc + 1;
    let reply = conn
        .get_keyboard_mapping(min_kc, count)
        .unwrap()
        .reply()
        .unwrap();
    (reply.keysyms_per_keycode, reply.keysyms)
}

pub fn clipboard_owner(display: &str) -> Window {
    let (conn, _) = RustConnection::connect(Some(display)).unwrap();
    let clip = intern(&conn, "CLIPBOARD");
    conn.get_selection_owner(clip)
        .unwrap()
        .reply()
        .unwrap()
        .owner
}

/// Reads `target_name` from `CLIPBOARD` using a fresh X11 client connection, handling both
/// direct properties and ICCCM `INCR` transfers.
pub fn read_clipboard_target(display: &str, target_name: &str) -> Option<(String, u8, Vec<u8>)> {
    let (conn, screen_num) = RustConnection::connect(Some(display)).unwrap();
    let root = conn.setup().roots[screen_num].root;
    let win = conn.generate_id().unwrap();
    conn.create_window(
        0,
        win,
        root,
        0,
        0,
        1,
        1,
        0,
        xproto::WindowClass::INPUT_ONLY,
        x11rb::COPY_FROM_PARENT,
        &xproto::CreateWindowAux::new().event_mask(xproto::EventMask::PROPERTY_CHANGE),
    )
    .unwrap()
    .check()
    .unwrap();

    let clip = intern(&conn, "CLIPBOARD");
    let target = intern(&conn, target_name);
    let prop = intern(&conn, "VOICEDECK_TEST_READ_PROP");
    let incr = intern(&conn, "INCR");

    conn.convert_selection(win, clip, target, prop, x11rb::CURRENT_TIME)
        .unwrap();
    conn.flush().unwrap();

    let deadline = Instant::now() + Duration::from_secs(3);
    let notify = loop {
        if let Ok(Some(Event::SelectionNotify(ev))) = conn.poll_for_event()
            && ev.requestor == win
            && ev.selection == clip
            && ev.target == target
        {
            break ev;
        }
        if Instant::now() >= deadline {
            return None;
        }
        thread::sleep(Duration::from_millis(2));
    };
    if notify.property == x11rb::NONE {
        return None;
    }

    let reply = conn
        .get_property(true, win, notify.property, AtomEnum::ANY, 0, u32::MAX / 4)
        .unwrap()
        .reply()
        .unwrap();
    if reply.type_ != incr {
        let type_name = atom_name(&conn, reply.type_);
        return Some((type_name, reply.format, reply.value));
    }

    let mut data = Vec::new();
    let mut actual_type = x11rb::NONE;
    let mut actual_format = 8u8;
    let mut chunk_deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if let Ok(Some(Event::PropertyNotify(ev))) = conn.poll_for_event()
            && ev.window == win
            && ev.atom == notify.property
            && ev.state == xproto::Property::NEW_VALUE
        {
            let chunk = conn
                .get_property(true, win, notify.property, AtomEnum::ANY, 0, u32::MAX / 4)
                .unwrap()
                .reply()
                .unwrap();
            conn.flush().unwrap();
            if actual_type == x11rb::NONE {
                actual_type = chunk.type_;
                actual_format = chunk.format;
            }
            if chunk.value.is_empty() {
                let type_name = atom_name(&conn, actual_type);
                return Some((type_name, actual_format, data));
            }
            data.extend_from_slice(&chunk.value);
            chunk_deadline = Instant::now() + Duration::from_secs(3);
        }
        if Instant::now() >= chunk_deadline {
            return None;
        }
        thread::sleep(Duration::from_millis(2));
    }
}

/// Sends an ICCCM `MULTIPLE` request asking for `targets` in one shot, returning retrieved bytes.
pub fn read_clipboard_multiple(display: &str, targets: &[&str]) -> Vec<Option<Vec<u8>>> {
    let (conn, screen_num) = RustConnection::connect(Some(display)).unwrap();
    let root = conn.setup().roots[screen_num].root;
    let win = conn.generate_id().unwrap();
    conn.create_window(
        0,
        win,
        root,
        0,
        0,
        1,
        1,
        0,
        xproto::WindowClass::INPUT_ONLY,
        x11rb::COPY_FROM_PARENT,
        &xproto::CreateWindowAux::new(),
    )
    .unwrap()
    .check()
    .unwrap();

    let clip = intern(&conn, "CLIPBOARD");
    let multiple = intern(&conn, "MULTIPLE");
    let atom_pair = intern(&conn, "ATOM_PAIR");
    let list_prop = intern(&conn, "VOICEDECK_TEST_MULTI_LIST");

    let mut pairs = Vec::with_capacity(targets.len() * 2);
    let mut prop_atoms = Vec::with_capacity(targets.len());
    for (idx, name) in targets.iter().enumerate() {
        let t = intern(&conn, name);
        let p = intern(&conn, &format!("VOICEDECK_TEST_MULTI_OUT_{idx}"));
        pairs.push(t);
        pairs.push(p);
        prop_atoms.push(p);
    }
    conn.change_property32(PropMode::REPLACE, win, list_prop, atom_pair, &pairs)
        .unwrap();
    conn.convert_selection(win, clip, multiple, list_prop, x11rb::CURRENT_TIME)
        .unwrap();
    conn.flush().unwrap();

    let deadline = Instant::now() + Duration::from_secs(3);
    let notify = loop {
        if let Ok(Some(Event::SelectionNotify(ev))) = conn.poll_for_event()
            && ev.requestor == win
            && ev.target == multiple
        {
            break ev;
        }
        assert!(
            Instant::now() < deadline,
            "MULTIPLE SelectionNotify timed out"
        );
        thread::sleep(Duration::from_millis(2));
    };
    assert_ne!(notify.property, x11rb::NONE);

    let updated = conn
        .get_property(true, win, list_prop, AtomEnum::ANY, 0, u32::MAX / 4)
        .unwrap()
        .reply()
        .unwrap();
    let words: Vec<u32> = updated
        .value
        .as_chunks::<4>()
        .0
        .iter()
        .map(|&b| u32::from_ne_bytes(b))
        .collect();

    let mut out = Vec::with_capacity(targets.len());
    for (idx, prop) in prop_atoms.into_iter().enumerate() {
        let result_prop = words.get(idx * 2 + 1).copied().unwrap_or(x11rb::NONE);
        if result_prop == x11rb::NONE {
            out.push(None);
        } else {
            let reply = conn
                .get_property(true, win, prop, AtomEnum::ANY, 0, u32::MAX / 4)
                .unwrap()
                .reply()
                .unwrap();
            out.push(Some(reply.value));
        }
    }
    out
}

/// Independent X11 client that owns `CLIPBOARD` and serves configured payloads (optionally via
/// ICCCM `INCR` streaming).
pub struct ExternalClipboardOwner {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

#[derive(Clone)]
pub struct ExternalEntry {
    pub target: String,
    pub type_name: String,
    pub format: u8,
    pub data: Vec<u8>,
    pub force_incr_chunk: Option<usize>,
}

impl ExternalClipboardOwner {
    pub fn spawn(display: &str, entries: Vec<ExternalEntry>) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let ready = Arc::new(AtomicBool::new(false));
        let d = display.to_owned();
        let s = Arc::clone(&stop);
        let r = Arc::clone(&ready);

        let thread = thread::spawn(move || run_external_owner(&d, entries, s, r));
        let deadline = Instant::now() + Duration::from_secs(3);
        while !ready.load(Ordering::Acquire) {
            assert!(
                Instant::now() < deadline,
                "ExternalClipboardOwner failed to start"
            );
            thread::sleep(Duration::from_millis(5));
        }
        Self {
            stop,
            thread: Some(thread),
        }
    }
}

impl Drop for ExternalClipboardOwner {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

struct PendingExtIncr {
    requestor: Window,
    property: Atom,
    type_atom: Atom,
    data: Vec<u8>,
    offset: usize,
    chunk: usize,
}

fn run_external_owner(
    display: &str,
    entries: Vec<ExternalEntry>,
    stop: Arc<AtomicBool>,
    ready: Arc<AtomicBool>,
) {
    let (conn, screen_num) = RustConnection::connect(Some(display)).unwrap();
    let root = conn.setup().roots[screen_num].root;
    let win = conn.generate_id().unwrap();
    conn.create_window(
        0,
        win,
        root,
        0,
        0,
        1,
        1,
        0,
        xproto::WindowClass::INPUT_ONLY,
        x11rb::COPY_FROM_PARENT,
        &xproto::CreateWindowAux::new().event_mask(xproto::EventMask::PROPERTY_CHANGE),
    )
    .unwrap()
    .check()
    .unwrap();

    let clip = intern(&conn, "CLIPBOARD");
    let targets_atom = intern(&conn, "TARGETS");
    let timestamp_atom = intern(&conn, "TIMESTAMP");
    let incr_atom = intern(&conn, "INCR");
    let atom_type = Atom::from(AtomEnum::ATOM);

    let mut by_atom: HashMap<Atom, (Atom, ExternalEntry)> = HashMap::new();
    let mut target_list = vec![targets_atom, timestamp_atom];
    for entry in entries {
        let t_atom = intern(&conn, &entry.target);
        let ty_atom = intern(&conn, &entry.type_name);
        target_list.push(t_atom);
        by_atom.insert(t_atom, (ty_atom, entry));
    }

    conn.set_selection_owner(win, clip, x11rb::CURRENT_TIME)
        .unwrap();
    conn.sync().unwrap();
    assert_eq!(
        conn.get_selection_owner(clip)
            .unwrap()
            .reply()
            .unwrap()
            .owner,
        win
    );
    ready.store(true, Ordering::Release);

    let mut incrs: Vec<PendingExtIncr> = Vec::new();
    while !stop.load(Ordering::Acquire) {
        while let Ok(Some(ev)) = conn.poll_for_event() {
            match ev {
                Event::SelectionClear(_) => return,
                Event::SelectionRequest(req) => {
                    let prop = if req.property == x11rb::NONE {
                        req.target
                    } else {
                        req.property
                    };
                    let mut reply_prop = x11rb::NONE;
                    if req.target == targets_atom {
                        let _ = conn.change_property32(
                            PropMode::REPLACE,
                            req.requestor,
                            prop,
                            atom_type,
                            &target_list,
                        );
                        reply_prop = prop;
                    } else if let Some((ty_atom, entry)) = by_atom.get(&req.target) {
                        if let Some(chunk) = entry.force_incr_chunk {
                            let _ = conn.change_window_attributes(
                                req.requestor,
                                &xproto::ChangeWindowAttributesAux::new()
                                    .event_mask(xproto::EventMask::PROPERTY_CHANGE),
                            );
                            let _ = conn.change_property32(
                                PropMode::REPLACE,
                                req.requestor,
                                prop,
                                incr_atom,
                                &[entry.data.len() as u32],
                            );
                            incrs.push(PendingExtIncr {
                                requestor: req.requestor,
                                property: prop,
                                type_atom: *ty_atom,
                                data: entry.data.clone(),
                                offset: 0,
                                chunk,
                            });
                            reply_prop = prop;
                        } else {
                            let count = match entry.format {
                                32 => entry.data.len() / 4,
                                16 => entry.data.len() / 2,
                                _ => entry.data.len(),
                            };
                            let _ = conn.change_property(
                                PropMode::REPLACE,
                                req.requestor,
                                prop,
                                *ty_atom,
                                entry.format,
                                count as u32,
                                &entry.data,
                            );
                            reply_prop = prop;
                        }
                    }
                    let notify = xproto::SelectionNotifyEvent {
                        response_type: xproto::SELECTION_NOTIFY_EVENT,
                        sequence: 0,
                        time: req.time,
                        requestor: req.requestor,
                        selection: req.selection,
                        target: req.target,
                        property: reply_prop,
                    };
                    let _ =
                        conn.send_event(false, req.requestor, xproto::EventMask::NO_EVENT, notify);
                    let _ = conn.flush();
                }
                Event::PropertyNotify(pn) if pn.state == xproto::Property::DELETE => {
                    if let Some(pos) = incrs
                        .iter()
                        .position(|s| s.requestor == pn.window && s.property == pn.atom)
                    {
                        let done = {
                            let s = &mut incrs[pos];
                            if s.offset >= s.data.len() {
                                let _ = conn.change_property8(
                                    PropMode::REPLACE,
                                    s.requestor,
                                    s.property,
                                    s.type_atom,
                                    &[],
                                );
                                true
                            } else {
                                let end = (s.offset + s.chunk).min(s.data.len());
                                let _ = conn.change_property8(
                                    PropMode::REPLACE,
                                    s.requestor,
                                    s.property,
                                    s.type_atom,
                                    &s.data[s.offset..end],
                                );
                                s.offset = end;
                                false
                            }
                        };
                        let _ = conn.flush();
                        if done {
                            incrs.swap_remove(pos);
                        }
                    }
                }
                _ => {}
            }
        }
        thread::sleep(Duration::from_millis(2));
    }
    let _ = conn.destroy_window(win);
    let _ = conn.flush();
}

pub(crate) fn intern(conn: &RustConnection, name: &str) -> Atom {
    conn.intern_atom(false, name.as_bytes())
        .unwrap()
        .reply()
        .unwrap()
        .atom
}

fn atom_name(conn: &RustConnection, atom: Atom) -> String {
    let reply = conn.get_atom_name(atom).unwrap().reply().unwrap();
    String::from_utf8_lossy(&reply.name).into_owned()
}
