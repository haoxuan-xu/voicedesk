//! Queries whether the current X11 foreground window belongs to the running process.

#[cfg(target_os = "linux")]
use std::collections::HashSet;

#[cfg(target_os = "linux")]
use x11rb::protocol::xproto::{self, Atom, AtomEnum, ConnectionExt as _, Window};
#[cfg(target_os = "linux")]
use x11rb::rust_connection::RustConnection;

/// Whether a window's reported `_NET_WM_PID` matches `current_pid`.
pub fn pid_matches_self(pid: Option<u32>, current_pid: u32) -> bool {
    pid.is_some_and(|pid| pid != 0 && pid == current_pid)
}

#[cfg(target_os = "linux")]
pub(crate) fn is_foreground_current_process(
    conn: &RustConnection,
    root: Window,
    current_pid: u32,
) -> bool {
    let Some(net_wm_pid) = intern_existing_atom(conn, "_NET_WM_PID") else {
        return false;
    };
    if let Some(net_active_window) = intern_existing_atom(conn, "_NET_ACTIVE_WINDOW")
        && let Some(active) =
            read_window_u32_property(conn, root, net_active_window, AtomEnum::WINDOW.into())
        && let Some(pid) = window_pid_walking_parents(conn, root, active, net_wm_pid)
    {
        return pid_matches_self(Some(pid), current_pid);
    }
    let Some(focus) = conn
        .get_input_focus()
        .ok()
        .and_then(|cookie| cookie.reply().ok())
        .map(|reply| reply.focus)
    else {
        return false;
    };
    let pointer_root = u32::from(xproto::InputFocus::POINTER_ROOT);
    if focus == x11rb::NONE || focus == pointer_root || focus == root {
        return false;
    }
    pid_matches_self(
        window_pid_walking_parents(conn, root, focus, net_wm_pid),
        current_pid,
    )
}

#[cfg(target_os = "linux")]
fn intern_existing_atom(conn: &RustConnection, name: &str) -> Option<Atom> {
    let atom = conn
        .intern_atom(true, name.as_bytes())
        .ok()?
        .reply()
        .ok()?
        .atom;
    (atom != x11rb::NONE).then_some(atom)
}

#[cfg(target_os = "linux")]
fn read_window_u32_property(
    conn: &RustConnection,
    window: Window,
    property: Atom,
    expected_type: Atom,
) -> Option<u32> {
    let reply = conn
        .get_property(false, window, property, expected_type, 0, 1)
        .ok()?
        .reply()
        .ok()?;
    if reply.format != 32 {
        return None;
    }
    reply.value32()?.next().filter(|&value| value != 0)
}

/// Walks from `window` up to `root` to find `_NET_WM_PID`, which toolkits set on top-level
/// client windows while input focus often rests on an inner child widget window.
#[cfg(target_os = "linux")]
fn window_pid_walking_parents(
    conn: &RustConnection,
    root: Window,
    mut current: Window,
    net_wm_pid: Atom,
) -> Option<u32> {
    let mut visited = HashSet::new();
    while current != x11rb::NONE && current != root && visited.insert(current) {
        if let Some(pid) =
            read_window_u32_property(conn, current, net_wm_pid, AtomEnum::CARDINAL.into())
        {
            return Some(pid);
        }
        let tree = conn.query_tree(current).ok()?.reply().ok()?;
        current = tree.parent;
    }
    None
}
