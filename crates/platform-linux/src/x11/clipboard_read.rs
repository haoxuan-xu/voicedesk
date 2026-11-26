//! Reads the current external `CLIPBOARD` selection owner's targets and payloads using ICCCM
//! `ConvertSelection`, supporting both direct properties and `INCR` streaming transfers.

use std::collections::{HashSet, VecDeque};
use std::thread;
use std::time::{Duration, Instant};

use dictation_types::{AppError, AppResult};
use x11rb::connection::Connection;
use x11rb::errors::ConnectionError;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{self, Atom, AtomEnum, ConnectionExt as _, PropMode, Window};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

use crate::clipboard_contents::{
    ClipboardEntry, ClipboardSnapshot, FORMAT_BYTES, FORMAT_U32, TargetKind, classify_target,
};
use crate::config::InsertionTuning;
use crate::x11::atoms::{AtomCache, ClipboardAtoms};

enum SelectionRead {
    Ok {
        type_atom: Atom,
        format: u8,
        data: Vec<u8>,
    },
    Refused,
    TooLarge,
    TimedOut,
}

enum PropertyRead {
    Ok((Atom, u8, Vec<u8>)),
    TooLarge,
}

/// Waits until an event matching `predicate` arrives or `deadline` passes. Non-matching events
/// are appended to `deferred` so the clipboard loop processes them in order afterward.
pub(crate) fn wait_event_until<T>(
    conn: &RustConnection,
    deferred: &mut VecDeque<Event>,
    deadline: Instant,
    mut predicate: impl FnMut(&Event) -> Option<T>,
) -> Result<Option<T>, ConnectionError> {
    loop {
        while let Some(event) = conn.poll_for_event()? {
            if let Some(matched) = predicate(&event) {
                return Ok(Some(matched));
            }
            deferred.push_back(event);
        }
        if Instant::now() >= deadline {
            return Ok(None);
        }
        thread::sleep(Duration::from_millis(1));
    }
}

/// Obtains a valid X server timestamp via zero-length property append (ICCCM Section 2.1).
pub(crate) fn acquire_server_timestamp(
    conn: &RustConnection,
    window: Window,
    timestamp_prop: Atom,
    deferred: &mut VecDeque<Event>,
    timeout: Duration,
) -> AppResult<xproto::Timestamp> {
    conn.change_property8(
        PropMode::APPEND,
        window,
        timestamp_prop,
        timestamp_prop,
        &[],
    )
    .map_err(|err| AppError::injection(format!("could not request X11 timestamp: {err}")))?;
    conn.flush()
        .map_err(|err| AppError::injection(format!("could not flush X11 timestamp: {err}")))?;

    let deadline = Instant::now() + timeout;
    let matched = wait_event_until(conn, deferred, deadline, |event| match event {
        Event::PropertyNotify(ev) if ev.window == window && ev.atom == timestamp_prop => {
            Some(ev.time)
        }
        _ => None,
    })
    .map_err(|err| {
        AppError::injection(format!("X11 connection failed reading timestamp: {err}"))
    })?;

    matched.ok_or_else(|| AppError::timeout("timed out waiting for X11 server timestamp"))
}

/// Snapshots all safe targets from an external `CLIPBOARD` owner within configured size limits.
pub(crate) fn snapshot_external_clipboard(
    conn: &RustConnection,
    window: Window,
    atoms: &ClipboardAtoms,
    atom_cache: &mut AtomCache,
    cfg: &InsertionTuning,
    deferred: &mut VecDeque<Event>,
) -> AppResult<ClipboardSnapshot> {
    let req_timeout = Duration::from_millis(cfg.clipboard_request_timeout_ms);
    let incr_timeout = Duration::from_millis(cfg.clipboard_incr_chunk_timeout_ms);
    let ts = acquire_server_timestamp(conn, window, atoms.timestamp_prop, deferred, req_timeout)?;

    let targets_read = request_selection_data(
        conn,
        window,
        atoms,
        atoms.targets,
        ts,
        req_timeout,
        incr_timeout,
        cfg.max_restore_target_bytes,
        deferred,
    )?;

    match targets_read {
        SelectionRead::TimedOut | SelectionRead::TooLarge => Ok(ClipboardSnapshot::Unreadable),
        SelectionRead::Refused => read_legacy_fallback(
            conn,
            window,
            atoms,
            atom_cache,
            ts,
            req_timeout,
            incr_timeout,
            cfg.max_restore_target_bytes,
            deferred,
        ),
        SelectionRead::Ok { format, data, .. } => {
            if format != FORMAT_U32 || !data.len().is_multiple_of(4) {
                return Ok(ClipboardSnapshot::Unreadable);
            }
            let mut seen = HashSet::new();
            let mut entries = Vec::new();
            let mut dropped = false;
            let mut total_bytes = 0usize;

            for &chunk in data.as_chunks::<4>().0 {
                let atom = u32::from_ne_bytes(chunk);
                if atom == x11rb::NONE || !seen.insert(atom) {
                    continue;
                }
                let Ok(name) = atom_cache.name_of(conn, atom) else {
                    dropped = true;
                    continue;
                };
                match classify_target(&name) {
                    TargetKind::Metadata => continue,
                    TargetKind::Unsupported => {
                        dropped = true;
                        continue;
                    }
                    TargetKind::SafeData => {}
                }
                let remaining = cfg.max_restore_total_bytes.saturating_sub(total_bytes);
                let limit = cfg.max_restore_target_bytes.min(remaining);
                if limit == 0 {
                    dropped = true;
                    continue;
                }
                match request_selection_data(
                    conn,
                    window,
                    atoms,
                    atom,
                    ts,
                    req_timeout,
                    incr_timeout,
                    limit,
                    deferred,
                )? {
                    SelectionRead::Ok {
                        type_atom,
                        format,
                        data,
                    } => {
                        let Ok(type_name) = atom_cache.name_of(conn, type_atom) else {
                            dropped = true;
                            continue;
                        };
                        total_bytes = total_bytes.saturating_add(data.len());
                        entries.push(ClipboardEntry {
                            target: name,
                            type_name,
                            format,
                            data,
                        });
                    }
                    SelectionRead::Refused | SelectionRead::TooLarge => {
                        dropped = true;
                    }
                    SelectionRead::TimedOut => {
                        dropped = true;
                        break;
                    }
                }
            }
            Ok(ClipboardSnapshot::from_captured(true, entries, dropped))
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn read_legacy_fallback(
    conn: &RustConnection,
    window: Window,
    atoms: &ClipboardAtoms,
    atom_cache: &mut AtomCache,
    ts: xproto::Timestamp,
    req_timeout: Duration,
    incr_timeout: Duration,
    max_bytes: usize,
    deferred: &mut VecDeque<Event>,
) -> AppResult<ClipboardSnapshot> {
    for (atom, fallback_name) in [(atoms.utf8_string, "UTF8_STRING"), (atoms.string, "STRING")] {
        if let SelectionRead::Ok {
            type_atom,
            format,
            data,
        } = request_selection_data(
            conn,
            window,
            atoms,
            atom,
            ts,
            req_timeout,
            incr_timeout,
            max_bytes,
            deferred,
        )? {
            let type_name = atom_cache
                .name_of(conn, type_atom)
                .unwrap_or_else(|_| fallback_name.to_owned());
            return Ok(ClipboardSnapshot::from_captured(
                true,
                vec![ClipboardEntry {
                    target: fallback_name.to_owned(),
                    type_name,
                    format,
                    data,
                }],
                false,
            ));
        }
    }
    Ok(ClipboardSnapshot::Unreadable)
}

#[allow(clippy::too_many_arguments)]
fn request_selection_data(
    conn: &RustConnection,
    window: Window,
    atoms: &ClipboardAtoms,
    target: Atom,
    timestamp: xproto::Timestamp,
    req_timeout: Duration,
    incr_timeout: Duration,
    max_bytes: usize,
    deferred: &mut VecDeque<Event>,
) -> AppResult<SelectionRead> {
    let _ = conn.delete_property(window, atoms.selection_prop);
    conn.convert_selection(
        window,
        atoms.clipboard,
        target,
        atoms.selection_prop,
        timestamp,
    )
    .map_err(|err| AppError::injection(format!("X11 ConvertSelection failed: {err}")))?;
    conn.flush()
        .map_err(|err| AppError::injection(format!("X11 flush failed: {err}")))?;

    let deadline = Instant::now() + req_timeout;
    let notify = wait_event_until(conn, deferred, deadline, |event| match event {
        Event::SelectionNotify(ev)
            if ev.requestor == window && ev.selection == atoms.clipboard && ev.target == target =>
        {
            Some(*ev)
        }
        _ => None,
    })
    .map_err(|err| AppError::injection(format!("X11 selection read failed: {err}")))?;

    let Some(notify) = notify else {
        return Ok(SelectionRead::TimedOut);
    };
    if notify.property == x11rb::NONE {
        return Ok(SelectionRead::Refused);
    }

    let read = read_property_bounded(conn, window, notify.property, max_bytes)?;
    let _ = conn.delete_property(window, notify.property);
    let _ = conn.flush();

    let (type_atom, format, data) = match read {
        PropertyRead::Ok(v) => v,
        PropertyRead::TooLarge => return Ok(SelectionRead::TooLarge),
    };

    if type_atom != atoms.incr {
        return Ok(SelectionRead::Ok {
            type_atom,
            format,
            data,
        });
    }

    if format == FORMAT_U32
        && let Some(bytes) = data.get(..4).and_then(|s| <[u8; 4]>::try_from(s).ok())
        && (u32::from_ne_bytes(bytes) as usize) > max_bytes
    {
        return Ok(SelectionRead::TooLarge);
    }

    read_incr_stream(
        conn,
        window,
        notify.property,
        incr_timeout,
        max_bytes,
        deferred,
    )
}

fn read_property_bounded(
    conn: &RustConnection,
    window: Window,
    property: Atom,
    max_bytes: usize,
) -> AppResult<PropertyRead> {
    let word_limit = u32::try_from((max_bytes.saturating_add(3)) / 4)
        .unwrap_or(u32::MAX)
        .max(1);
    let reply = conn
        .get_property(false, window, property, AtomEnum::ANY, 0, word_limit)
        .map_err(|err| AppError::injection(format!("X11 GetProperty failed: {err}")))?
        .reply()
        .map_err(|err| AppError::injection(format!("X11 GetProperty reply failed: {err}")))?;

    let total_bytes = reply
        .value
        .len()
        .saturating_add(usize::try_from(reply.bytes_after).unwrap_or(usize::MAX));
    if total_bytes > max_bytes {
        return Ok(PropertyRead::TooLarge);
    }
    if reply.bytes_after == 0 {
        return Ok(PropertyRead::Ok((reply.type_, reply.format, reply.value)));
    }

    let mut data = reply.value;
    let mut offset_words = u32::try_from(data.len() / 4).unwrap_or(u32::MAX);
    while data.len() < total_bytes {
        let remaining_bytes = total_bytes - data.len();
        let ask_words = u32::try_from((remaining_bytes.saturating_add(3)) / 4)
            .unwrap_or(u32::MAX)
            .max(1);
        let next = conn
            .get_property(
                false,
                window,
                property,
                AtomEnum::ANY,
                offset_words,
                ask_words,
            )
            .map_err(|err| AppError::injection(format!("X11 GetProperty failed: {err}")))?
            .reply()
            .map_err(|err| AppError::injection(format!("X11 GetProperty reply failed: {err}")))?;
        if next.value.is_empty() {
            break;
        }
        data.extend_from_slice(&next.value);
        if data.len() > max_bytes {
            return Ok(PropertyRead::TooLarge);
        }
        offset_words = u32::try_from(data.len() / 4).unwrap_or(u32::MAX);
        if next.bytes_after == 0 {
            break;
        }
    }
    Ok(PropertyRead::Ok((reply.type_, reply.format, data)))
}

fn read_incr_stream(
    conn: &RustConnection,
    window: Window,
    property: Atom,
    chunk_timeout: Duration,
    max_bytes: usize,
    deferred: &mut VecDeque<Event>,
) -> AppResult<SelectionRead> {
    let mut assembled = Vec::new();
    let mut payload_type = x11rb::NONE;
    let mut payload_format = FORMAT_BYTES;

    loop {
        let deadline = Instant::now() + chunk_timeout;
        let arrived = wait_event_until(conn, deferred, deadline, |event| match event {
            Event::PropertyNotify(ev)
                if ev.window == window
                    && ev.atom == property
                    && ev.state == xproto::Property::NEW_VALUE =>
            {
                Some(())
            }
            _ => None,
        })
        .map_err(|err| AppError::injection(format!("X11 INCR read failed: {err}")))?;

        if arrived.is_none() {
            return Ok(SelectionRead::TimedOut);
        }

        let remaining = max_bytes.saturating_sub(assembled.len());
        let chunk = read_property_bounded(conn, window, property, remaining)?;
        let _ = conn.delete_property(window, property);
        let _ = conn.flush();

        let (chunk_type, chunk_format, bytes) = match chunk {
            PropertyRead::Ok(v) => v,
            PropertyRead::TooLarge => return Ok(SelectionRead::TooLarge),
        };
        if payload_type == x11rb::NONE {
            payload_type = chunk_type;
            payload_format = chunk_format;
        }
        if bytes.is_empty() {
            return Ok(SelectionRead::Ok {
                type_atom: payload_type,
                format: payload_format,
                data: assembled,
            });
        }
        assembled.extend_from_slice(&bytes);
    }
}
