//! Wayland registry discovery and binding for `ext_data_control_manager_v1` (preferred) or
//! `zwlr_data_control_manager_v1`.

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::config::InsertionTuning;
use crate::wayland::data_control_client::ClientState;
use crate::wayland::data_control_state::WaylandClipboardSupport;
use crate::wayland::data_control_state::proto::{
    DC_MANAGER_GET_DATA_DEVICE, EXT_DATA_CONTROL_MANAGER, WL_CALLBACK_EV_DONE,
    WL_DISPLAY_EV_DELETE_ID, WL_DISPLAY_EV_ERROR, WL_DISPLAY_GET_REGISTRY, WL_DISPLAY_SYNC,
    WL_REGISTRY_BIND, WL_REGISTRY_EV_GLOBAL, WL_SEAT_INTERFACE, WLR_DATA_CONTROL_MANAGER,
};
use crate::wayland::wire::{
    IdAllocator, MessageBuilder, MessageReader, WL_DISPLAY_ID, WireSocket, poll_single_fd,
};

/// Connects to `socket_path`, discovers `wl_seat` and a supported data-control manager, binds
/// the data device, and synchronizes once so any pre-existing clipboard offer has arrived.
pub(crate) fn handshake(
    socket_path: &Path,
    tuning: Arc<Mutex<InsertionTuning>>,
    timeout: Duration,
) -> Option<(ClientState, WaylandClipboardSupport)> {
    let mut socket = WireSocket::connect(socket_path).ok()?;
    let mut ids = IdAllocator::new();
    let registry_id = ids.alloc().ok()?;
    let cb_id = ids.alloc().ok()?;

    let mut get_reg = MessageBuilder::new();
    get_reg.put_u32(registry_id);
    socket
        .send_message(
            &get_reg
                .finish(WL_DISPLAY_ID, WL_DISPLAY_GET_REGISTRY)
                .ok()?,
            None,
            timeout,
        )
        .ok()?;

    let mut sync_msg = MessageBuilder::new();
    sync_msg.put_u32(cb_id);
    socket
        .send_message(
            &sync_msg.finish(WL_DISPLAY_ID, WL_DISPLAY_SYNC).ok()?,
            None,
            timeout,
        )
        .ok()?;

    let mut seat_global: Option<u32> = None;
    let mut ext_global: Option<u32> = None;
    let mut wlr_global: Option<u32> = None;

    let deadline = Instant::now() + timeout;
    'registry: loop {
        socket.read_available().ok()?;
        while let Some(ev) = socket.pop_event().ok()? {
            if ev.object_id == cb_id && ev.opcode == WL_CALLBACK_EV_DONE {
                break 'registry;
            }
            if ev.object_id == WL_DISPLAY_ID {
                let mut r = MessageReader::new(&ev.payload);
                if ev.opcode == WL_DISPLAY_EV_ERROR {
                    return None;
                }
                if ev.opcode == WL_DISPLAY_EV_DELETE_ID
                    && let Some(id) = r.read_u32()
                {
                    ids.recycle(id);
                }
            } else if ev.object_id == registry_id && ev.opcode == WL_REGISTRY_EV_GLOBAL {
                let mut r = MessageReader::new(&ev.payload);
                if let (Some(name), Some(iface), Some(_ver)) =
                    (r.read_u32(), r.read_string(), r.read_u32())
                {
                    if iface == WL_SEAT_INTERFACE && seat_global.is_none() {
                        seat_global = Some(name);
                    } else if iface == EXT_DATA_CONTROL_MANAGER {
                        ext_global = Some(name);
                    } else if iface == WLR_DATA_CONTROL_MANAGER {
                        wlr_global = Some(name);
                    }
                }
            }
        }
        let left = deadline.checked_duration_since(Instant::now())?;
        if !poll_single_fd(socket.raw_fd(), libc::POLLIN, left).ok()? {
            return None;
        }
    }

    let seat_name = seat_global?;
    let (manager_name, manager_iface, support) = match (ext_global, wlr_global) {
        (Some(name), _) => (
            name,
            EXT_DATA_CONTROL_MANAGER,
            WaylandClipboardSupport::ExtDataControl,
        ),
        (None, Some(name)) => (
            name,
            WLR_DATA_CONTROL_MANAGER,
            WaylandClipboardSupport::WlrDataControl,
        ),
        (None, None) => return None,
    };

    let seat_id = ids.alloc().ok()?;
    let manager_id = ids.alloc().ok()?;
    let device_id = ids.alloc().ok()?;

    let mut bind_seat = MessageBuilder::new();
    bind_seat
        .put_u32(seat_name)
        .put_string(WL_SEAT_INTERFACE)
        .put_u32(1)
        .put_u32(seat_id);
    socket
        .send_message(
            &bind_seat.finish(registry_id, WL_REGISTRY_BIND).ok()?,
            None,
            timeout,
        )
        .ok()?;

    let mut bind_mgr = MessageBuilder::new();
    bind_mgr
        .put_u32(manager_name)
        .put_string(manager_iface)
        .put_u32(1)
        .put_u32(manager_id);
    socket
        .send_message(
            &bind_mgr.finish(registry_id, WL_REGISTRY_BIND).ok()?,
            None,
            timeout,
        )
        .ok()?;

    let mut get_dev = MessageBuilder::new();
    get_dev.put_u32(device_id).put_u32(seat_id);
    socket
        .send_message(
            &get_dev
                .finish(manager_id, DC_MANAGER_GET_DATA_DEVICE)
                .ok()?,
            None,
            timeout,
        )
        .ok()?;

    let mut state = ClientState::new(socket, ids, manager_id, device_id, tuning);
    state.sync(timeout).ok()?;
    Some((state, support))
}
