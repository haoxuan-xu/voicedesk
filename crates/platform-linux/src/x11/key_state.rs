//! Live X11 keyboard and pointer button state queries used to recover from missed releases.

use std::sync::Arc;

use x11rb::protocol::xinput::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{self, Atom, AtomEnum, ConnectionExt as _};
use x11rb::rust_connection::RustConnection;

use crate::x11::keys::{X11Button, X11Keycode};
use crate::x11::modifier_guard::SlaveKeymaps;
use crate::x11::shortcut_matcher::KeyState;

const XTEST_DEVICE_PROP: &[u8] = b"XTEST Device";

pub(crate) fn intern_xtest_prop_atom(conn: &RustConnection) -> Option<Atom> {
    let atom = conn
        .intern_atom(true, XTEST_DEVICE_PROP)
        .ok()?
        .reply()
        .ok()?
        .atom;
    (atom != x11rb::NONE).then_some(atom)
}

fn is_xtest_slave(
    conn: &RustConnection,
    info: &xinput::XIDeviceInfo,
    xtest_prop_atom: Option<Atom>,
) -> bool {
    if let Some(atom) = xtest_prop_atom
        && let Ok(cookie) =
            conn.xinput_xi_get_property(info.deviceid, false, atom, AtomEnum::INTEGER.into(), 0, 1)
        && let Ok(reply) = cookie.reply()
        && reply.type_ != x11rb::NONE
        && let Some(flag) = reply.items.as_data8().and_then(|v| v.first().copied())
    {
        return flag != 0;
    }
    String::from_utf8_lossy(&info.name)
        .to_ascii_uppercase()
        .contains("XTEST")
}

/// Returns device IDs of all enabled XTest slave keyboards on `conn`.
pub(crate) fn query_xtest_keyboard_ids(conn: &RustConnection) -> Vec<xinput::DeviceId> {
    let xtest_prop_atom = intern_xtest_prop_atom(conn);
    let Ok(cookie) = conn.xinput_xi_query_device(u16::from(xinput::Device::ALL)) else {
        return Vec::new();
    };
    let Ok(reply) = cookie.reply() else {
        return Vec::new();
    };
    reply
        .infos
        .iter()
        .filter(|info| info.type_ == xinput::DeviceType::SLAVE_KEYBOARD && info.enabled)
        .filter(|info| is_xtest_slave(conn, info, xtest_prop_atom))
        .map(|info| info.deviceid)
        .collect()
}

/// Queries per-device key bitmasks across enabled XInput slave keyboards, split into physical
/// keyboards and XTest virtual keyboards.
pub(crate) fn query_slave_keymaps(
    conn: &RustConnection,
    xtest_prop_atom: Option<Atom>,
) -> Option<SlaveKeymaps> {
    let reply = conn
        .xinput_xi_query_device(u16::from(xinput::Device::ALL))
        .ok()?
        .reply()
        .ok()?;
    let mut out = SlaveKeymaps::default();
    let mut queried_any = false;
    for info in &reply.infos {
        if info.type_ != xinput::DeviceType::SLAVE_KEYBOARD || !info.enabled {
            continue;
        }
        let Ok(dev_id) = u8::try_from(info.deviceid) else {
            continue;
        };
        let Ok(open_cookie) = conn.xinput_open_device(dev_id) else {
            continue;
        };
        if open_cookie.reply().is_err() {
            continue;
        }
        let state_reply = conn
            .xinput_query_device_state(dev_id)
            .ok()
            .and_then(|c| c.reply().ok());
        let _ = conn.xinput_close_device(dev_id);
        let Some(state_reply) = state_reply else {
            continue;
        };
        queried_any = true;
        let target = if is_xtest_slave(conn, info, xtest_prop_atom) {
            &mut out.xtest
        } else {
            &mut out.physical
        };
        for class in state_reply.classes {
            if let xinput::InputStateData::Key(keys) = class.data {
                for (dst, src) in target.iter_mut().zip(keys.keys.iter()) {
                    *dst |= *src;
                }
            }
        }
    }
    queried_any.then_some(out)
}

pub(crate) struct X11KeyState {
    conn: Arc<RustConnection>,
    root: xproto::Window,
    master_pointer: Option<xinput::DeviceId>,
}

impl X11KeyState {
    pub(crate) fn new(conn: Arc<RustConnection>, root: xproto::Window) -> Self {
        let master_pointer = find_master_pointer(&conn);
        Self {
            conn,
            root,
            master_pointer,
        }
    }
}

fn find_master_pointer(conn: &RustConnection) -> Option<xinput::DeviceId> {
    let reply = conn
        .xinput_xi_query_device(u16::from(xinput::Device::ALL_MASTER))
        .ok()?
        .reply()
        .ok()?;
    reply
        .infos
        .into_iter()
        .find(|info| info.type_ == xinput::DeviceType::MASTER_POINTER)
        .map(|info| info.deviceid)
}

impl KeyState for X11KeyState {
    fn key_down(&self, keycode: X11Keycode) -> bool {
        let Ok(cookie) = self.conn.query_keymap() else {
            return false;
        };
        let Ok(reply) = cookie.reply() else {
            return false;
        };
        let byte = usize::from(keycode / 8);
        let bit = 1u8 << (keycode % 8);
        reply.keys.get(byte).is_some_and(|&mask| mask & bit != 0)
    }

    fn button_down(&self, button: X11Button) -> bool {
        if let Some(pointer) = self.master_pointer
            && let Ok(cookie) = self.conn.xinput_xi_query_pointer(self.root, pointer)
            && let Ok(reply) = cookie.reply()
        {
            let byte_index = usize::from(button / 8);
            let bit = 1u8 << (button % 8);
            let word_index = byte_index / 4;
            let byte_in_word = byte_index % 4;
            return reply.buttons.get(word_index).is_some_and(|word| {
                let bytes = word.to_ne_bytes();
                bytes[byte_in_word] & bit != 0
            });
        }
        let Ok(cookie) = self.conn.query_pointer(self.root) else {
            return false;
        };
        let Ok(reply) = cookie.reply() else {
            return false;
        };
        let mask = match button {
            1 => xproto::KeyButMask::BUTTON1,
            2 => xproto::KeyButMask::BUTTON2,
            3 => xproto::KeyButMask::BUTTON3,
            _ => return false,
        };
        reply.mask.contains(mask)
    }
}
