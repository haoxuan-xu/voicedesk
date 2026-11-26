//! Applies and removes passive X11 root-window grabs (`XGrabKey` / `XGrabButton`) and reads the
//! live modifier mapping from the X server.

use dictation_types::ShortcutId;
use x11rb::connection::Connection;
use x11rb::errors::{ConnectionError, ReplyError};
use x11rb::protocol::xproto::{self, ConnectionExt as _};
use x11rb::rust_connection::RustConnection;

use crate::x11::grabs::{ButtonGrab, GrabPlan, KeyGrab, ModifierMap};

pub(crate) enum GrabSyncError {
    Connection(ConnectionError),
    Rejected(String),
}

pub(crate) fn read_modifier_map(conn: &RustConnection) -> Result<ModifierMap, ReplyError> {
    let mod_reply = conn.get_modifier_mapping()?.reply()?;
    let min_keycode = conn.setup().min_keycode;
    let max_keycode = conn.setup().max_keycode;
    let count = max_keycode.saturating_sub(min_keycode).saturating_add(1);
    let kb_reply = conn.get_keyboard_mapping(min_keycode, count)?.reply()?;
    Ok(ModifierMap::from_x11_tables(
        usize::from(mod_reply.keycodes_per_modifier()),
        &mod_reply.keycodes,
        min_keycode,
        usize::from(kb_reply.keysyms_per_keycode),
        &kb_reply.keysyms,
    ))
}

/// Applies the diff between `active` and `desired` passive grabs on `root`.
///
/// Uses `GrabMode::SYNC` on the grabbed device so sided combinations (`LeftControl + Space`) can
/// inspect which side is held and either swallow (`ASYNC_KEYBOARD`) or replay (`REPLAY_KEYBOARD`)
/// without dropping the other side's chords. New grabs are established before old ones are
/// released so a `BadAccess` conflict rolls back only the newly added grabs and leaves `active`
/// intact.
pub(crate) fn sync_grabs(
    conn: &RustConnection,
    root: xproto::Window,
    active: &mut GrabPlan,
    desired: &GrabPlan,
) -> Result<(), GrabSyncError> {
    grab_additions(conn, root, active, desired)?;
    ungrab_stale(conn, root, active, desired).map_err(GrabSyncError::Connection)?;
    flush_and_sync(conn).map_err(GrabSyncError::Connection)
}

/// Applies passive grabs independently per binding so one conflicting binding never prevents
/// other bindings from being grabbed or updated (used on startup and `MappingNotify`).
///
/// Any partial lock-mask grabs acquired for a rejected binding are rolled back immediately while
/// grabs for accepted bindings remain active. Returns `(id, reason)` for each rejected binding.
pub(crate) fn sync_grabs_best_effort(
    conn: &RustConnection,
    root: xproto::Window,
    active: &mut GrabPlan,
    per_binding: &[(ShortcutId, GrabPlan)],
) -> Result<Vec<(ShortcutId, String)>, ConnectionError> {
    let mut accepted = GrabPlan::default();
    let mut rejected = Vec::new();

    for (id, plan) in per_binding {
        let mut candidate = active.clone();
        candidate.keys.extend(plan.keys.iter().copied());
        candidate.buttons.extend(plan.buttons.iter().copied());
        match grab_additions(conn, root, active, &candidate) {
            Ok(()) => {
                accepted.keys.extend(plan.keys.iter().copied());
                accepted.buttons.extend(plan.buttons.iter().copied());
            }
            Err(GrabSyncError::Rejected(reason)) => rejected.push((id.clone(), reason)),
            Err(GrabSyncError::Connection(err)) => return Err(err),
        }
    }

    ungrab_stale(conn, root, active, &accepted)?;
    flush_and_sync(conn)?;
    Ok(rejected)
}

fn grab_additions(
    conn: &RustConnection,
    root: xproto::Window,
    active: &mut GrabPlan,
    desired: &GrabPlan,
) -> Result<(), GrabSyncError> {
    let diff = active.diff(desired);
    if diff.grab_keys.is_empty() && diff.grab_buttons.is_empty() {
        return Ok(());
    }

    let mut key_cookies: Vec<(KeyGrab, _)> = Vec::with_capacity(diff.grab_keys.len());
    for grab in diff.grab_keys {
        let cookie = conn
            .grab_key(
                false,
                root,
                xproto::ModMask::from(grab.modifiers),
                grab.keycode,
                xproto::GrabMode::ASYNC,
                xproto::GrabMode::SYNC,
            )
            .map_err(GrabSyncError::Connection)?;
        key_cookies.push((grab, cookie));
    }

    let mut button_cookies: Vec<(ButtonGrab, _)> = Vec::with_capacity(diff.grab_buttons.len());
    for grab in diff.grab_buttons {
        let cookie = conn
            .grab_button(
                false,
                root,
                xproto::EventMask::BUTTON_PRESS | xproto::EventMask::BUTTON_RELEASE,
                xproto::GrabMode::SYNC,
                xproto::GrabMode::ASYNC,
                x11rb::NONE,
                x11rb::NONE,
                xproto::ButtonIndex::from(grab.button),
                xproto::ModMask::from(grab.modifiers),
            )
            .map_err(GrabSyncError::Connection)?;
        button_cookies.push((grab, cookie));
    }

    conn.flush().map_err(GrabSyncError::Connection)?;

    let mut added_keys = Vec::with_capacity(key_cookies.len());
    let mut added_buttons = Vec::with_capacity(button_cookies.len());
    let mut rejected: Option<String> = None;

    for (grab, cookie) in key_cookies {
        match cookie.check() {
            Ok(()) => added_keys.push(grab),
            Err(ReplyError::X11Error(err)) => {
                if rejected.is_none() {
                    rejected = Some(format_key_grab_error(grab, err.error_kind));
                }
            }
            Err(ReplyError::ConnectionError(err)) => return Err(GrabSyncError::Connection(err)),
        }
    }
    for (grab, cookie) in button_cookies {
        match cookie.check() {
            Ok(()) => added_buttons.push(grab),
            Err(ReplyError::X11Error(err)) => {
                if rejected.is_none() {
                    rejected = Some(format_button_grab_error(grab, err.error_kind));
                }
            }
            Err(ReplyError::ConnectionError(err)) => return Err(GrabSyncError::Connection(err)),
        }
    }

    if let Some(reason) = rejected {
        for grab in &added_keys {
            let _ = conn.ungrab_key(grab.keycode, root, xproto::ModMask::from(grab.modifiers));
        }
        for grab in &added_buttons {
            let _ = conn.ungrab_button(
                xproto::ButtonIndex::from(grab.button),
                root,
                xproto::ModMask::from(grab.modifiers),
            );
        }
        let _ = conn.flush();
        if let Ok(cookie) = conn.get_input_focus() {
            let _ = cookie.reply();
        }
        return Err(GrabSyncError::Rejected(reason));
    }

    for grab in added_keys {
        active.keys.insert(grab);
    }
    for grab in added_buttons {
        active.buttons.insert(grab);
    }
    Ok(())
}

fn ungrab_stale(
    conn: &RustConnection,
    root: xproto::Window,
    active: &mut GrabPlan,
    desired: &GrabPlan,
) -> Result<(), ConnectionError> {
    let diff = active.diff(desired);
    for grab in &diff.ungrab_keys {
        conn.ungrab_key(grab.keycode, root, xproto::ModMask::from(grab.modifiers))?;
        active.keys.remove(grab);
    }
    for grab in &diff.ungrab_buttons {
        conn.ungrab_button(
            xproto::ButtonIndex::from(grab.button),
            root,
            xproto::ModMask::from(grab.modifiers),
        )?;
        active.buttons.remove(grab);
    }
    Ok(())
}

fn flush_and_sync(conn: &RustConnection) -> Result<(), ConnectionError> {
    conn.flush()?;
    match conn.get_input_focus()?.reply() {
        Ok(_) | Err(ReplyError::X11Error(_)) => Ok(()),
        Err(ReplyError::ConnectionError(err)) => Err(err),
    }
}

fn format_key_grab_error(grab: KeyGrab, kind: x11rb::protocol::ErrorKind) -> String {
    if kind == x11rb::protocol::ErrorKind::Access {
        format!(
            "X11 key grab (keycode {}, modifiers 0x{:X}) is already held by another application",
            grab.keycode, grab.modifiers
        )
    } else {
        format!(
            "X11 rejected key grab (keycode {}, modifiers 0x{:X}): {kind:?}",
            grab.keycode, grab.modifiers
        )
    }
}

fn format_button_grab_error(grab: ButtonGrab, kind: x11rb::protocol::ErrorKind) -> String {
    if kind == x11rb::protocol::ErrorKind::Access {
        format!(
            "X11 button grab (button {}, modifiers 0x{:X}) is already held by another application",
            grab.button, grab.modifiers
        )
    } else {
        format!(
            "X11 rejected button grab (button {}, modifiers 0x{:X}): {kind:?}",
            grab.button, grab.modifiers
        )
    }
}

pub(crate) fn ungrab_all(conn: &RustConnection, root: xproto::Window, active: &GrabPlan) {
    for grab in &active.keys {
        let _ = conn.ungrab_key(grab.keycode, root, xproto::ModMask::from(grab.modifiers));
    }
    for grab in &active.buttons {
        let _ = conn.ungrab_button(
            xproto::ButtonIndex::from(grab.button),
            root,
            xproto::ModMask::from(grab.modifiers),
        );
    }
}
