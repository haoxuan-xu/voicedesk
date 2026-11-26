//! Outgoing X11 property writes and ICCCM `INCR` streaming sender for large selection payloads.

use std::time::{Duration, Instant};

use x11rb::connection::{Connection, RequestConnection};
use x11rb::errors::{ConnectionError, ReplyError};
use x11rb::protocol::xproto::{self, Atom, ConnectionExt as _, PropMode, Window};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

use crate::clipboard_contents::{FORMAT_BYTES, FORMAT_U16, FORMAT_U32};

/// Active outgoing `INCR` transfer feeding chunks as the requestor deletes our property.
pub(crate) struct IncrSend {
    requestor: Window,
    property: Atom,
    type_atom: Atom,
    format: u8,
    data: Vec<u8>,
    offset: usize,
    chunk_size: usize,
    last_activity: Instant,
}

fn max_direct_chunk_bytes(conn: &RustConnection) -> usize {
    let by_conn = conn.maximum_request_bytes() / 4;
    let capped = by_conn.min(usize::from(u16::MAX));
    (capped & !3).max(4)
}

/// Writes `data` directly onto `requestor.property`, or initiates an ICCCM `INCR` stream when
/// the payload exceeds a single safe request chunk.
#[allow(clippy::too_many_arguments)]
pub(crate) fn write_property_or_incr(
    conn: &RustConnection,
    incr_atom: Atom,
    requestor: Window,
    property: Atom,
    type_atom: Atom,
    format: u8,
    data: Vec<u8>,
    incr_sends: &mut Vec<IncrSend>,
) -> Result<bool, ConnectionError> {
    let chunk_size = max_direct_chunk_bytes(conn);
    if data.len() <= chunk_size {
        return write_raw_property(conn, requestor, property, type_atom, format, &data);
    }

    let watched = conn
        .change_window_attributes(
            requestor,
            &xproto::ChangeWindowAttributesAux::new()
                .event_mask(xproto::EventMask::PROPERTY_CHANGE),
        )?
        .check();
    if let Err(ReplyError::ConnectionError(err)) = watched {
        return Err(err);
    }
    if watched.is_err() {
        return Ok(false);
    }

    let size_hint = u32::try_from(data.len()).unwrap_or(u32::MAX);
    match conn
        .change_property32(
            PropMode::REPLACE,
            requestor,
            property,
            incr_atom,
            &[size_hint],
        )?
        .check()
    {
        Ok(()) => {
            incr_sends.push(IncrSend {
                requestor,
                property,
                type_atom,
                format,
                data,
                offset: 0,
                chunk_size,
                last_activity: Instant::now(),
            });
            Ok(true)
        }
        Err(ReplyError::X11Error(_)) => Ok(false),
        Err(ReplyError::ConnectionError(err)) => Err(err),
    }
}

/// Advances any matching outgoing `INCR` transfer when a requestor deletes its property.
pub(crate) fn advance_incr_send(
    conn: &RustConnection,
    ev: &xproto::PropertyNotifyEvent,
    incr_sends: &mut Vec<IncrSend>,
    chunk_timeout: Duration,
) -> Result<(), ConnectionError> {
    let now = Instant::now();
    incr_sends.retain(|send| now.saturating_duration_since(send.last_activity) <= chunk_timeout);
    if ev.state != xproto::Property::DELETE {
        return Ok(());
    }
    let Some(pos) = incr_sends
        .iter()
        .position(|send| send.requestor == ev.window && send.property == ev.atom)
    else {
        return Ok(());
    };

    let finished = {
        let send = &mut incr_sends[pos];
        send.last_activity = now;
        if send.offset >= send.data.len() {
            let _ = write_raw_property(
                conn,
                send.requestor,
                send.property,
                send.type_atom,
                send.format,
                &[],
            )?;
            true
        } else {
            let step = aligned_chunk_len(send.format, send.chunk_size);
            let end = (send.offset + step).min(send.data.len());
            let ok = write_raw_property(
                conn,
                send.requestor,
                send.property,
                send.type_atom,
                send.format,
                &send.data[send.offset..end],
            )?;
            send.offset = end;
            !ok
        }
    };
    conn.flush()?;
    if finished {
        incr_sends.swap_remove(pos);
    }
    Ok(())
}

fn aligned_chunk_len(format: u8, chunk_size: usize) -> usize {
    let unit = match format {
        FORMAT_U32 => 4,
        FORMAT_U16 => 2,
        _ => 1,
    };
    (chunk_size / unit).max(1) * unit
}

fn write_raw_property(
    conn: &RustConnection,
    window: Window,
    property: Atom,
    type_atom: Atom,
    format: u8,
    data: &[u8],
) -> Result<bool, ConnectionError> {
    let (format, count) = match format {
        FORMAT_U32 => (FORMAT_U32, data.len() / 4),
        FORMAT_U16 => (FORMAT_U16, data.len() / 2),
        _ => (FORMAT_BYTES, data.len()),
    };
    let count = u32::try_from(count).unwrap_or(u32::MAX);
    match conn
        .change_property(
            PropMode::REPLACE,
            window,
            property,
            type_atom,
            format,
            count,
            data,
        )?
        .check()
    {
        Ok(()) => Ok(true),
        Err(ReplyError::X11Error(_)) => Ok(false),
        Err(ReplyError::ConnectionError(err)) => Err(err),
    }
}
