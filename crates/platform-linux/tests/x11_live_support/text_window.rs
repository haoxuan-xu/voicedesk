#![cfg(target_os = "linux")]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use dictation_types::PasteShortcut;
use platform_linux::x11::keys::keysym;
use unicode_segmentation::UnicodeSegmentation;
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{self, AtomEnum, ConnectionExt as _, KeyButMask};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

use super::intern;

/// Real X11 focused window that decodes XTest `KeyPress` events via live `GetKeyboardMapping`,
/// handles `BackSpace` by extended grapheme cluster, and performs real `ConvertSelection` on
/// `Ctrl+V` when enabled.
pub struct LiveTextWindow {
    stop: Arc<AtomicBool>,
    state: Arc<Mutex<WindowState>>,
    thread: Option<JoinHandle<()>>,
}

struct WindowState {
    buffer: String,
    return_keys: usize,
    paste_chords: usize,
    received_shortcuts: Vec<PasteShortcut>,
    expected_shortcut: PasteShortcut,
    accept_paste: bool,
}

impl LiveTextWindow {
    pub fn spawn(display: &str, accept_paste: bool) -> Self {
        Self::spawn_for_shortcut(display, PasteShortcut::Standard, accept_paste)
    }

    pub fn spawn_for_shortcut(
        display: &str,
        expected_shortcut: PasteShortcut,
        accept_paste: bool,
    ) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let state = Arc::new(Mutex::new(WindowState {
            buffer: String::new(),
            return_keys: 0,
            paste_chords: 0,
            received_shortcuts: Vec::new(),
            expected_shortcut,
            accept_paste,
        }));
        let ready = Arc::new(AtomicBool::new(false));

        let d = display.to_owned();
        let s = Arc::clone(&stop);
        let st = Arc::clone(&state);
        let r = Arc::clone(&ready);

        let thread = thread::spawn(move || run_text_window(&d, s, st, r));
        let deadline = Instant::now() + Duration::from_secs(3);
        while !ready.load(Ordering::Acquire) {
            assert!(Instant::now() < deadline, "LiveTextWindow failed to start");
            thread::sleep(Duration::from_millis(5));
        }
        Self {
            stop,
            state,
            thread: Some(thread),
        }
    }

    pub fn set_accept_paste(&self, accept: bool) {
        self.state.lock().unwrap().accept_paste = accept;
    }

    pub fn clear(&self) {
        let mut st = self.state.lock().unwrap();
        st.buffer.clear();
        st.return_keys = 0;
        st.paste_chords = 0;
        st.received_shortcuts.clear();
    }

    pub fn buffer(&self) -> String {
        self.state.lock().unwrap().buffer.clone()
    }

    pub fn return_keys(&self) -> usize {
        self.state.lock().unwrap().return_keys
    }

    pub fn paste_chords(&self) -> usize {
        self.state.lock().unwrap().paste_chords
    }

    pub fn received_shortcuts(&self) -> Vec<PasteShortcut> {
        self.state.lock().unwrap().received_shortcuts.clone()
    }

    pub fn wait_for_buffer(&self, expected: &str, timeout: Duration) -> String {
        let deadline = Instant::now() + timeout;
        loop {
            let cur = self.buffer();
            if cur == expected || Instant::now() >= deadline {
                return cur;
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Drop for LiveTextWindow {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

fn run_text_window(
    display: &str,
    stop: Arc<AtomicBool>,
    state: Arc<Mutex<WindowState>>,
    ready: Arc<AtomicBool>,
) {
    let (conn, screen_num) = RustConnection::connect(Some(display)).unwrap();
    let root = conn.setup().roots[screen_num].root;
    let win = conn.generate_id().unwrap();
    conn.create_window(
        x11rb::COPY_FROM_PARENT as u8,
        win,
        root,
        0,
        0,
        240,
        120,
        0,
        xproto::WindowClass::INPUT_OUTPUT,
        x11rb::COPY_FROM_PARENT,
        &xproto::CreateWindowAux::new().event_mask(
            xproto::EventMask::KEY_PRESS
                | xproto::EventMask::KEY_RELEASE
                | xproto::EventMask::PROPERTY_CHANGE,
        ),
    )
    .unwrap()
    .check()
    .unwrap();
    conn.map_window(win).unwrap();
    conn.flush().unwrap();
    thread::sleep(Duration::from_millis(40));
    conn.set_input_focus(xproto::InputFocus::PARENT, win, x11rb::CURRENT_TIME)
        .unwrap();
    conn.sync().unwrap();

    let clip = intern(&conn, "CLIPBOARD");
    let utf8 = intern(&conn, "UTF8_STRING");
    let paste_prop = intern(&conn, "VOICEDECK_TEST_PASTE_PROP");

    let min_kc = conn.setup().min_keycode;
    let max_kc = conn.setup().max_keycode;
    let mut map = read_map(&conn, min_kc, max_kc);
    ready.store(true, Ordering::Release);

    while !stop.load(Ordering::Acquire) {
        while let Ok(Some(ev)) = conn.poll_for_event() {
            match ev {
                Event::MappingNotify(_) => {
                    map = read_map(&conn, min_kc, max_kc);
                }
                Event::KeyPress(kp) => {
                    let sym = lookup_sym(&map, min_kc, kp.detail, kp.state);
                    let ctrl = kp.state.contains(KeyButMask::CONTROL);
                    let shift = kp.state.contains(KeyButMask::SHIFT);
                    let alt_or_super =
                        kp.state.contains(KeyButMask::MOD1) || kp.state.contains(KeyButMask::MOD4);
                    let detected_paste = if alt_or_super {
                        None
                    } else if ctrl && !shift && (sym == keysym::V_LOWER || sym == keysym::V_UPPER) {
                        Some(PasteShortcut::Standard)
                    } else if ctrl && shift && (sym == keysym::V_LOWER || sym == keysym::V_UPPER) {
                        Some(PasteShortcut::CtrlShiftV)
                    } else if !ctrl && shift && sym == keysym::INSERT {
                        Some(PasteShortcut::ShiftInsert)
                    } else {
                        None
                    };
                    if let Some(shortcut) = detected_paste {
                        let accept = {
                            let mut st = state.lock().unwrap();
                            st.received_shortcuts.push(shortcut);
                            if shortcut == st.expected_shortcut {
                                st.paste_chords += 1;
                                st.accept_paste
                            } else {
                                false
                            }
                        };
                        if accept {
                            conn.convert_selection(win, clip, utf8, paste_prop, kp.time)
                                .unwrap();
                            conn.flush().unwrap();
                        }
                    } else if !ctrl && !alt_or_super {
                        let mut st = state.lock().unwrap();
                        match sym {
                            keysym::BACKSPACE => {
                                let mut clusters: Vec<&str> = st.buffer.graphemes(true).collect();
                                clusters.pop();
                                st.buffer = clusters.concat();
                            }
                            keysym::RETURN => st.return_keys += 1,
                            keysym::LINEFEED => st.buffer.push('\n'),
                            keysym::TAB => st.buffer.push('\t'),
                            s => {
                                if let Some(ch) = keysym_to_char(s) {
                                    st.buffer.push(ch);
                                }
                            }
                        }
                    }
                }
                Event::SelectionNotify(sn) if sn.requestor == win && sn.property != x11rb::NONE => {
                    if let Ok(Ok(prop)) = conn
                        .get_property(true, win, sn.property, AtomEnum::ANY, 0, u32::MAX / 4)
                        .map(|c| c.reply())
                    {
                        let text = String::from_utf8_lossy(&prop.value);
                        state.lock().unwrap().buffer.push_str(&text);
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

fn read_map(conn: &RustConnection, min_kc: u8, max_kc: u8) -> (usize, Vec<u32>) {
    let count = max_kc - min_kc + 1;
    let reply = conn
        .get_keyboard_mapping(min_kc, count)
        .unwrap()
        .reply()
        .unwrap();
    (usize::from(reply.keysyms_per_keycode.max(1)), reply.keysyms)
}

fn lookup_sym(map: &(usize, Vec<u32>), min_kc: u8, keycode: u8, state: KeyButMask) -> u32 {
    if keycode < min_kc {
        return 0;
    }
    let width = map.0;
    let idx = usize::from(keycode - min_kc) * width;
    let Some(row) = map.1.get(idx..idx + width) else {
        return 0;
    };
    let shifted = state.contains(KeyButMask::SHIFT);
    let caps = state.contains(KeyButMask::LOCK);
    let col0 = row.first().copied().unwrap_or(0);
    let col1 = row.get(1).copied().unwrap_or(0);
    let is_letter = (0x61..=0x7A).contains(&col0) && (col1 == 0 || col1 == col0 - 0x20);
    let effective_shift = if is_letter && caps { !shifted } else { shifted };
    if effective_shift {
        if col1 != 0 {
            col1
        } else if (0x61..=0x7A).contains(&col0) {
            col0 - 0x20
        } else {
            col0
        }
    } else {
        col0
    }
}

fn keysym_to_char(sym: u32) -> Option<char> {
    if (0x20..=0x7E).contains(&sym) || (0xA0..=0xFF).contains(&sym) {
        char::from_u32(sym)
    } else if (keysym::UNICODE_BASE..=keysym::UNICODE_BASE + keysym::UNICODE_MAX).contains(&sym) {
        char::from_u32(sym - keysym::UNICODE_BASE)
    } else {
        None
    }
}
