//! X11 synthetic keyboard injection via XTest (`XTestFakeKeyEvent`), temporary keyboard mapping
//! (`ChangeKeyboardMapping`) for characters absent from the layout, XInput slave keyboard state
//! queries, and active `GrabKeyboard` detection.

use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use dictation_types::{AppError, AppResult, PasteShortcut};
use x11rb::connection::Connection;
use x11rb::errors::{ConnectionError, ReplyError};
use x11rb::protocol::xinput::ConnectionExt as _;
use x11rb::protocol::xproto::{self, Atom, ConnectionExt as _, KeyButMask, Window};
use x11rb::protocol::xtest::{self, ConnectionExt as _};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

use crate::config::InsertionTuning;
use crate::insertion_parts::{Keyboard, KeyboardGrabProbe};
use crate::x11::connection::connect_x11;
use crate::x11::foreground;
use crate::x11::key_state::{intern_xtest_prop_atom, query_slave_keymaps};
use crate::x11::keymap::{KeyStroke, KeymapTable, TempSlot, active_group_from_state};
use crate::x11::keys::{X11Keycode, mod_bits};
use crate::x11::modifier_guard::{ModifierBackend, ModifierReleaseGuard, SlaveKeymaps};
use crate::x11::suppression::SyntheticKeySuppression;

struct KeyboardConn {
    conn: RustConnection,
    root: Window,
    xtest_prop_atom: Option<Atom>,
}

struct X11ModifierBackend<'a> {
    conn: &'a RustConnection,
    root: Window,
    xtest_prop_atom: Option<Atom>,
}

impl ModifierBackend for X11ModifierBackend<'_> {
    fn query_master_keymap(&self) -> AppResult<[u8; 32]> {
        query_keymap_bits(self.conn)
    }

    fn query_slave_keymaps(&self) -> Option<SlaveKeymaps> {
        query_slave_keymaps(self.conn, self.xtest_prop_atom)
    }

    fn fake_key(&self, keycode: X11Keycode, press: bool) -> AppResult<()> {
        fake_key(self.conn, self.root, keycode, press)
    }

    fn flush(&self) -> AppResult<()> {
        self.conn
            .flush()
            .map_err(|err| AppError::injection(format!("X11 flush failed: {err}")))
    }

    fn sync(&self) -> AppResult<()> {
        self.conn
            .sync()
            .map_err(|err| AppError::injection(format!("X11 sync failed: {err}")))
    }
}

/// XTest-backed keyboard injector and grab probe sharing a single dedicated X11 connection.
#[derive(Clone)]
pub(crate) struct X11Keyboard {
    inner: Arc<Mutex<KeyboardConn>>,
    tuning: Arc<Mutex<InsertionTuning>>,
    suppression: Arc<SyntheticKeySuppression>,
}

impl X11Keyboard {
    pub(crate) fn connect(
        display: Option<&str>,
        tuning: Arc<Mutex<InsertionTuning>>,
        suppression: Arc<SyntheticKeySuppression>,
    ) -> AppResult<Self> {
        let (conn, screen_num) = connect_x11(display)?;
        require_xtest(&conn)?;
        let _ = conn.xinput_xi_query_version(2, 2).map(|c| c.reply());
        let xtest_prop_atom = intern_xtest_prop_atom(&conn);
        let root = conn.setup().roots[screen_num].root;
        Ok(Self {
            inner: Arc::new(Mutex::new(KeyboardConn {
                conn,
                root,
                xtest_prop_atom,
            })),
            tuning,
            suppression,
        })
    }

    fn current_tuning(&self) -> InsertionTuning {
        self.tuning
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

fn require_xtest(conn: &RustConnection) -> AppResult<()> {
    conn.xtest_get_version(2, 1)
        .map_err(|err| match err {
            ConnectionError::UnsupportedExtension => {
                AppError::unsupported("the X11 server does not support the XTEST extension")
            }
            other => AppError::injection(format!("could not query XTEST version: {other}")),
        })?
        .reply()
        .map_err(|err| match err {
            ReplyError::ConnectionError(ConnectionError::UnsupportedExtension)
            | ReplyError::X11Error(_) => {
                AppError::unsupported("the X11 server does not support the XTEST extension")
            }
            other => AppError::injection(format!("could not query XTEST version: {other}")),
        })?;
    Ok(())
}

fn read_keymap_table(conn: &RustConnection) -> AppResult<KeymapTable> {
    let min_keycode = conn.setup().min_keycode;
    let max_keycode = conn.setup().max_keycode;
    let count = max_keycode.saturating_sub(min_keycode).saturating_add(1);
    let kb_cookie = conn
        .get_keyboard_mapping(min_keycode, count)
        .map_err(|err| AppError::injection(format!("X11 GetKeyboardMapping failed: {err}")))?;
    let mod_cookie = conn
        .get_modifier_mapping()
        .map_err(|err| AppError::injection(format!("X11 GetModifierMapping failed: {err}")))?;
    let kb = kb_cookie.reply().map_err(|err| {
        AppError::injection(format!("X11 GetKeyboardMapping reply failed: {err}"))
    })?;
    let mods = mod_cookie.reply().map_err(|err| {
        AppError::injection(format!("X11 GetModifierMapping reply failed: {err}"))
    })?;

    Ok(KeymapTable::from_x11_tables(
        min_keycode,
        max_keycode,
        kb.keysyms_per_keycode,
        kb.keysyms,
        usize::from(mods.keycodes_per_modifier()),
        &mods.keycodes,
    ))
}

fn query_keymap_bits(conn: &RustConnection) -> AppResult<[u8; 32]> {
    conn.query_keymap()
        .map_err(|err| AppError::injection(format!("X11 QueryKeymap failed: {err}")))?
        .reply()
        .map(|reply| reply.keys)
        .map_err(|err| AppError::injection(format!("X11 QueryKeymap reply failed: {err}")))
}

fn fake_key(
    conn: &RustConnection,
    root: Window,
    keycode: X11Keycode,
    press: bool,
) -> AppResult<()> {
    let event_type = if press {
        xproto::KEY_PRESS_EVENT
    } else {
        xproto::KEY_RELEASE_EVENT
    };
    xtest::fake_input(
        conn,
        event_type,
        keycode,
        x11rb::CURRENT_TIME,
        root,
        0,
        0,
        0,
    )
    .map_err(|err| AppError::injection(format!("XTestFakeKeyEvent failed: {err}")))?;
    Ok(())
}

/// Applies temporary `ChangeKeyboardMapping` entries and unconditionally restores the exact
/// original rows on drop, even if an error occurs mid-batch.
struct TemporaryKeymapGuard<'a> {
    conn: &'a RustConnection,
    table: &'a KeymapTable,
    slots: &'a [TempSlot],
}

impl<'a> TemporaryKeymapGuard<'a> {
    fn apply(
        conn: &'a RustConnection,
        table: &'a KeymapTable,
        slots: &'a [TempSlot],
    ) -> AppResult<Self> {
        let patches = table.apply_patches(slots);
        let guard = Self { conn, table, slots };
        for patch in patches {
            conn.change_keyboard_mapping(
                patch.keycode_count,
                patch.first_keycode,
                patch.keysyms_per_keycode,
                &patch.keysyms,
            )
            .map_err(|err| AppError::injection(format!("X11 ChangeKeyboardMapping failed: {err}")))?
            .check()
            .map_err(|err| {
                AppError::injection(format!("X11 ChangeKeyboardMapping rejected: {err}"))
            })?;
        }
        conn.sync()
            .map_err(|err| AppError::injection(format!("X11 keymap sync failed: {err}")))?;
        Ok(guard)
    }
}

impl Drop for TemporaryKeymapGuard<'_> {
    fn drop(&mut self) {
        for patch in self.table.restore_patches(self.slots) {
            let _ = self.conn.change_keyboard_mapping(
                patch.keycode_count,
                patch.first_keycode,
                patch.keysyms_per_keycode,
                &patch.keysyms,
            );
        }
        let _ = self.conn.flush();
        let _ = self.conn.sync();
    }
}

fn send_stroke(
    conn: &RustConnection,
    root: Window,
    shift_keycode: X11Keycode,
    stroke: KeyStroke,
) -> AppResult<()> {
    if stroke.shift {
        fake_key(conn, root, shift_keycode, true)?;
        let res = fake_key(conn, root, stroke.keycode, true)
            .and_then(|()| fake_key(conn, root, stroke.keycode, false));
        let up = fake_key(conn, root, shift_keycode, false);
        res?;
        up?;
    } else {
        fake_key(conn, root, stroke.keycode, true)?;
        fake_key(conn, root, stroke.keycode, false)?;
    }
    conn.flush()
        .map_err(|err| AppError::injection(format!("X11 flush failed: {err}")))
}

impl Keyboard for X11Keyboard {
    fn goes_to_self(&self) -> bool {
        let guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        foreground::is_foreground_current_process(&guard.conn, guard.root, std::process::id())
    }

    fn paste(&self, shortcut: PasteShortcut) -> AppResult<()> {
        let guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let conn = &guard.conn;
        let root = guard.root;
        let xtest_prop_atom = guard.xtest_prop_atom;

        let table = read_keymap_table(conn)?;
        let keymap_bits = query_keymap_bits(conn)?;
        let plan = table.plan_paste(shortcut, &keymap_bits);
        let _mods = ModifierReleaseGuard::release(
            X11ModifierBackend {
                conn,
                root,
                xtest_prop_atom,
            },
            plan.release_modifiers.clone(),
            &self.suppression,
        )?;
        let _paste_suppression = self.suppression.guard(plan.synthesized_keycodes());

        let mut pressed_mods = Vec::with_capacity(plan.press_modifiers.len());
        let mut action_result = Ok(());
        for &modifier in &plan.press_modifiers {
            if let Err(err) = fake_key(conn, root, modifier, true) {
                action_result = Err(err);
                break;
            }
            pressed_mods.push(modifier);
        }
        if action_result.is_ok() {
            action_result = fake_key(conn, root, plan.key, true)
                .and_then(|()| fake_key(conn, root, plan.key, false));
        }
        let mut release_result = Ok(());
        for &modifier in pressed_mods.iter().rev() {
            if let Err(err) = fake_key(conn, root, modifier, false)
                && release_result.is_ok()
            {
                release_result = Err(err);
            }
        }
        if action_result.is_err() || release_result.is_err() {
            let _ = conn.flush();
            let _ = conn.sync();
            action_result?;
            release_result?;
        }
        conn.flush()
            .map_err(|err| AppError::injection(format!("X11 flush failed: {err}")))?;
        conn.sync()
            .map_err(|err| AppError::injection(format!("X11 paste sync failed: {err}")))
    }

    fn backspace(&self) -> AppResult<()> {
        let guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let conn = &guard.conn;
        let root = guard.root;
        let xtest_prop_atom = guard.xtest_prop_atom;

        let table = read_keymap_table(conn)?;
        let keymap_bits = query_keymap_bits(conn)?;
        let interfering = table.held_interfering_modifiers(&keymap_bits, mod_bits::NONE);
        let _mods = ModifierReleaseGuard::release(
            X11ModifierBackend {
                conn,
                root,
                xtest_prop_atom,
            },
            interfering,
            &self.suppression,
        )?;

        let bs = table.backspace_keycode();
        let _bs_suppression = self.suppression.guard([bs]);
        fake_key(conn, root, bs, true)?;
        fake_key(conn, root, bs, false)?;
        conn.flush()
            .map_err(|err| AppError::injection(format!("X11 flush failed: {err}")))?;
        conn.sync()
            .map_err(|err| AppError::injection(format!("X11 backspace sync failed: {err}")))
    }

    fn type_text(&self, text: &str, key_interval: Duration) -> AppResult<()> {
        if text.is_empty() {
            return Ok(());
        }
        let cfg = self.current_tuning();
        let guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        let conn = &guard.conn;
        let root = guard.root;
        let xtest_prop_atom = guard.xtest_prop_atom;

        let table = read_keymap_table(conn)?;
        let keymap_bits = query_keymap_bits(conn)?;
        let pointer = conn
            .query_pointer(root)
            .map_err(|err| AppError::injection(format!("X11 QueryPointer failed: {err}")))?
            .reply()
            .map_err(|err| AppError::injection(format!("X11 QueryPointer reply failed: {err}")))?;
        let caps_lock = pointer.mask.contains(KeyButMask::LOCK);
        let active_group = active_group_from_state(u16::from(pointer.mask));

        let batches = table
            .plan_typing(text, caps_lock, active_group)
            .map_err(AppError::injection)?;
        if batches.is_empty() {
            return Ok(());
        }

        let interfering = table.held_interfering_modifiers(&keymap_bits, mod_bits::NONE);
        let _mods = ModifierReleaseGuard::release(
            X11ModifierBackend {
                conn,
                root,
                xtest_prop_atom,
            },
            interfering,
            &self.suppression,
        )?;
        let shift_keycode = table.shift_keycode();
        let sync_delay = Duration::from_millis(cfg.keymap_sync_delay_ms);
        let restore_delay = Duration::from_millis(cfg.keymap_restore_delay_ms);

        let mut sent_any = false;
        for batch in &batches {
            let mut batch_keys = Vec::new();
            if batch.strokes.iter().any(|stroke| stroke.shift) {
                batch_keys.push(shift_keycode);
            }
            for stroke in &batch.strokes {
                if !batch_keys.contains(&stroke.keycode) {
                    batch_keys.push(stroke.keycode);
                }
            }
            let _batch_suppression = self.suppression.guard(batch_keys);
            let _temp_guard = if batch.temp_slots.is_empty() {
                None
            } else {
                let g = TemporaryKeymapGuard::apply(conn, &table, &batch.temp_slots)?;
                if !sync_delay.is_zero() {
                    thread::sleep(sync_delay);
                }
                Some(g)
            };

            for &stroke in &batch.strokes {
                if sent_any && !key_interval.is_zero() {
                    thread::sleep(key_interval);
                }
                sent_any = true;
                send_stroke(conn, root, shift_keycode, stroke)?;
            }
            conn.sync()
                .map_err(|err| AppError::injection(format!("X11 typing sync failed: {err}")))?;
            if _temp_guard.is_some() && !restore_delay.is_zero() {
                thread::sleep(restore_delay);
            }
        }
        Ok(())
    }
}

impl KeyboardGrabProbe for X11Keyboard {
    fn is_keyboard_grabbed(&self) -> bool {
        let guard = self.inner.lock().unwrap_or_else(PoisonError::into_inner);
        probe_keyboard_grab(&guard.conn, guard.root)
    }
}

/// Probes whether another client holds an active `GrabKeyboard`.
///
/// Grabbing the current focus window itself avoids generating `FocusOut`/`FocusIn` events on
/// X servers when ungrabbed, falling back to `root` only when focus is `None`, `PointerRoot`,
/// or not viewable.
fn probe_keyboard_grab(conn: &RustConnection, root: Window) -> bool {
    let focus = conn
        .get_input_focus()
        .ok()
        .and_then(|c| c.reply().ok())
        .map(|r| r.focus)
        .unwrap_or(x11rb::NONE);

    let pointer_root = u32::from(xproto::InputFocus::POINTER_ROOT);
    if focus != x11rb::NONE
        && focus != pointer_root
        && let Some(grabbed) = try_probe_on_window(conn, focus)
    {
        return grabbed;
    }
    try_probe_on_window(conn, root).unwrap_or(false)
}

fn try_probe_on_window(conn: &RustConnection, window: Window) -> Option<bool> {
    let reply = conn
        .grab_keyboard(
            true,
            window,
            x11rb::CURRENT_TIME,
            xproto::GrabMode::ASYNC,
            xproto::GrabMode::ASYNC,
        )
        .ok()?
        .reply()
        .ok()?;
    match reply.status {
        xproto::GrabStatus::SUCCESS => {
            let _ = conn.ungrab_keyboard(x11rb::CURRENT_TIME);
            let _ = conn.flush();
            Some(false)
        }
        xproto::GrabStatus::ALREADY_GRABBED | xproto::GrabStatus::FROZEN => Some(true),
        _ => None,
    }
}
