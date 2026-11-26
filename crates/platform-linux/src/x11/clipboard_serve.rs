//! Serves ICCCM `SelectionRequest` events (including `TARGETS`, `TIMESTAMP`, `MULTIPLE`) for
//! the currently owned X11 `CLIPBOARD` selection.

use std::sync::Arc;

use x11rb::connection::Connection;
use x11rb::errors::{ConnectionError, ReplyError};
use x11rb::protocol::xproto::{self, Atom, AtomEnum, ConnectionExt as _, PropMode, Window};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

use crate::clipboard_contents::{
    ClipboardContents, ClipboardEntry, ClipboardSnapshot, FORMAT_BYTES, FORMAT_U32, encode_latin1,
};
use crate::insertion_parts::{OwnershipToken, TextOffer};
use crate::x11::atoms::{AtomCache, ClipboardAtoms};
use crate::x11::clipboard_incr::{IncrSend, write_property_or_incr};

/// What our clipboard window currently serves as `CLIPBOARD` owner.
pub(crate) enum OwnedSelection {
    None,
    Text {
        token: OwnershipToken,
        timestamp: xproto::Timestamp,
        text: String,
        transient: bool,
        offer: Option<Arc<TextOffer>>,
    },
    Restored {
        token: OwnershipToken,
        timestamp: xproto::Timestamp,
        contents: ClipboardContents,
    },
}

impl OwnedSelection {
    pub(crate) fn token(&self) -> Option<OwnershipToken> {
        match self {
            Self::None => None,
            Self::Text { token, .. } | Self::Restored { token, .. } => Some(*token),
        }
    }

    pub(crate) fn timestamp(&self) -> Option<xproto::Timestamp> {
        match self {
            Self::None => None,
            Self::Text { timestamp, .. } | Self::Restored { timestamp, .. } => Some(*timestamp),
        }
    }

    pub(crate) fn notify_replaced(&self) {
        if let Self::Text {
            offer: Some(offer), ..
        } = self
        {
            offer.note_replaced();
        }
    }

    pub(crate) fn notify_read(&self) {
        if let Self::Text {
            offer: Some(offer), ..
        } = self
        {
            offer.note_read();
        }
    }

    pub(crate) fn snapshot_self(&self) -> ClipboardSnapshot {
        match self {
            Self::None => ClipboardSnapshot::Contents(ClipboardContents::empty()),
            Self::Restored { contents, .. } => ClipboardSnapshot::Contents(contents.clone()),
            Self::Text { text, .. } => {
                let entries = vec![
                    ClipboardEntry::utf8("UTF8_STRING", text),
                    ClipboardEntry {
                        target: "text/plain;charset=utf-8".to_owned(),
                        type_name: "text/plain;charset=utf-8".to_owned(),
                        format: FORMAT_BYTES,
                        data: text.as_bytes().to_vec(),
                    },
                    ClipboardEntry {
                        target: "text/plain".to_owned(),
                        type_name: "text/plain".to_owned(),
                        format: FORMAT_BYTES,
                        data: text.as_bytes().to_vec(),
                    },
                    ClipboardEntry {
                        target: "STRING".to_owned(),
                        type_name: "STRING".to_owned(),
                        format: FORMAT_BYTES,
                        data: encode_latin1(text),
                    },
                ];
                ClipboardSnapshot::Contents(ClipboardContents { entries })
            }
        }
    }
}

struct ServedPayload {
    type_atom: Atom,
    format: u8,
    data: Vec<u8>,
    counts_as_read: bool,
}

/// X11 timestamps are 32-bit wrapping millisecond counters; compares `a < b` in modular order.
pub(crate) fn is_older_timestamp(a: xproto::Timestamp, b: xproto::Timestamp) -> bool {
    a != b && b.wrapping_sub(a) < (u32::MAX / 2)
}

pub(crate) fn handle_selection_request(
    conn: &RustConnection,
    atoms: &ClipboardAtoms,
    atom_cache: &mut AtomCache,
    owned: &OwnedSelection,
    incr_sends: &mut Vec<IncrSend>,
    req: &xproto::SelectionRequestEvent,
) -> Result<(), ConnectionError> {
    let Some(owned_ts) = owned.timestamp() else {
        return send_selection_notify(conn, req, x11rb::NONE);
    };
    if req.selection != atoms.clipboard
        || (req.time != x11rb::CURRENT_TIME && is_older_timestamp(req.time, owned_ts))
    {
        return send_selection_notify(conn, req, x11rb::NONE);
    }
    if req.target == atoms.multiple {
        return handle_multiple_request(conn, atoms, atom_cache, owned, incr_sends, req);
    }

    let dest_prop = if req.property == x11rb::NONE {
        req.target
    } else {
        req.property
    };
    let Some(payload) = build_payload(conn, atoms, atom_cache, owned, req.target) else {
        return send_selection_notify(conn, req, x11rb::NONE);
    };
    let counts_as_read = payload.counts_as_read;
    let wrote = write_property_or_incr(
        conn,
        atoms.incr,
        req.requestor,
        dest_prop,
        payload.type_atom,
        payload.format,
        payload.data,
        incr_sends,
    )?;
    if wrote {
        send_selection_notify(conn, req, dest_prop)?;
        if counts_as_read {
            owned.notify_read();
        }
    } else {
        send_selection_notify(conn, req, x11rb::NONE)?;
    }
    Ok(())
}

fn handle_multiple_request(
    conn: &RustConnection,
    atoms: &ClipboardAtoms,
    atom_cache: &mut AtomCache,
    owned: &OwnedSelection,
    incr_sends: &mut Vec<IncrSend>,
    req: &xproto::SelectionRequestEvent,
) -> Result<(), ConnectionError> {
    if req.property == x11rb::NONE {
        return send_selection_notify(conn, req, x11rb::NONE);
    }
    let Some(mut pairs) = read_multiple_pairs(conn, req.requestor, req.property)? else {
        return send_selection_notify(conn, req, x11rb::NONE);
    };
    let mut modified = false;
    let mut any_content_read = false;
    for (sub_target, sub_prop) in &mut pairs {
        if *sub_prop == x11rb::NONE || *sub_target == atoms.multiple {
            continue;
        }
        let Some(payload) = build_payload(conn, atoms, atom_cache, owned, *sub_target) else {
            *sub_prop = x11rb::NONE;
            modified = true;
            continue;
        };
        let counts_as_read = payload.counts_as_read;
        let wrote = write_property_or_incr(
            conn,
            atoms.incr,
            req.requestor,
            *sub_prop,
            payload.type_atom,
            payload.format,
            payload.data,
            incr_sends,
        )?;
        if wrote {
            any_content_read |= counts_as_read;
        } else {
            *sub_prop = x11rb::NONE;
            modified = true;
        }
    }
    if modified {
        let mut flat = Vec::with_capacity(pairs.len() * 2);
        for (t, p) in pairs {
            flat.push(t);
            flat.push(p);
        }
        let _ = conn
            .change_property32(
                PropMode::REPLACE,
                req.requestor,
                req.property,
                atoms.atom_pair,
                &flat,
            )?
            .check();
    }
    send_selection_notify(conn, req, req.property)?;
    if any_content_read {
        owned.notify_read();
    }
    Ok(())
}

fn build_payload(
    conn: &RustConnection,
    atoms: &ClipboardAtoms,
    atom_cache: &mut AtomCache,
    owned: &OwnedSelection,
    target: Atom,
) -> Option<ServedPayload> {
    if target == atoms.timestamp {
        let ts = owned.timestamp()?;
        return Some(ServedPayload {
            type_atom: atoms.integer,
            format: FORMAT_U32,
            data: ts.to_ne_bytes().to_vec(),
            counts_as_read: false,
        });
    }
    if target == atoms.targets {
        let atoms_list = match owned {
            OwnedSelection::None => return None,
            OwnedSelection::Text { transient, .. } => atoms.offered_text_targets(*transient),
            OwnedSelection::Restored { contents, .. } => {
                let mut list = vec![atoms.targets, atoms.timestamp, atoms.multiple];
                for entry in &contents.entries {
                    if let Ok(atom) = atom_cache.intern(conn, &entry.target)
                        && !list.contains(&atom)
                    {
                        list.push(atom);
                    }
                }
                list
            }
        };
        let mut bytes = Vec::with_capacity(atoms_list.len() * 4);
        for atom in atoms_list {
            bytes.extend_from_slice(&atom.to_ne_bytes());
        }
        return Some(ServedPayload {
            type_atom: atoms.atom,
            format: FORMAT_U32,
            data: bytes,
            counts_as_read: false,
        });
    }

    match owned {
        OwnedSelection::None => None,
        OwnedSelection::Text {
            text, transient, ..
        } => {
            if target == atoms.utf8_string || target == atoms.text {
                Some(ServedPayload {
                    type_atom: atoms.utf8_string,
                    format: FORMAT_BYTES,
                    data: text.as_bytes().to_vec(),
                    counts_as_read: true,
                })
            } else if target == atoms.text_plain_utf8 {
                Some(ServedPayload {
                    type_atom: atoms.text_plain_utf8,
                    format: FORMAT_BYTES,
                    data: text.as_bytes().to_vec(),
                    counts_as_read: true,
                })
            } else if target == atoms.text_plain {
                Some(ServedPayload {
                    type_atom: atoms.text_plain,
                    format: FORMAT_BYTES,
                    data: text.as_bytes().to_vec(),
                    counts_as_read: true,
                })
            } else if target == atoms.string {
                Some(ServedPayload {
                    type_atom: atoms.string,
                    format: FORMAT_BYTES,
                    data: encode_latin1(text),
                    counts_as_read: true,
                })
            } else if *transient && target == atoms.password_hint {
                Some(ServedPayload {
                    type_atom: atoms.text_plain,
                    format: FORMAT_BYTES,
                    data: b"secret".to_vec(),
                    counts_as_read: false,
                })
            } else {
                None
            }
        }
        OwnedSelection::Restored { contents, .. } => {
            let target_name = atom_cache.name_of(conn, target).ok()?;
            let entry = contents.entry_for(&target_name)?;
            let type_atom = atom_cache.intern(conn, &entry.type_name).ok()?;
            Some(ServedPayload {
                type_atom,
                format: entry.format,
                data: entry.data.clone(),
                counts_as_read: false,
            })
        }
    }
}

fn send_selection_notify(
    conn: &RustConnection,
    req: &xproto::SelectionRequestEvent,
    property: Atom,
) -> Result<(), ConnectionError> {
    let notify = xproto::SelectionNotifyEvent {
        response_type: xproto::SELECTION_NOTIFY_EVENT,
        sequence: 0,
        time: req.time,
        requestor: req.requestor,
        selection: req.selection,
        target: req.target,
        property,
    };
    conn.send_event(false, req.requestor, xproto::EventMask::NO_EVENT, notify)?;
    conn.flush()
}

fn read_multiple_pairs(
    conn: &RustConnection,
    requestor: Window,
    property: Atom,
) -> Result<Option<Vec<(Atom, Atom)>>, ConnectionError> {
    let reply = match conn
        .get_property(
            false,
            requestor,
            property,
            AtomEnum::ANY,
            0,
            u32::from(u16::MAX),
        )?
        .reply()
    {
        Ok(reply) => reply,
        Err(ReplyError::X11Error(_)) => return Ok(None),
        Err(ReplyError::ConnectionError(err)) => return Err(err),
    };
    if reply.format != FORMAT_U32 || !reply.value.len().is_multiple_of(4) {
        return Ok(None);
    }
    let words = reply.value.as_chunks::<4>().0;
    if !words.len().is_multiple_of(2) {
        return Ok(None);
    }
    let mut pairs = Vec::with_capacity(words.len() / 2);
    for &[target_bytes, prop_bytes] in words.as_chunks::<2>().0 {
        pairs.push((
            u32::from_ne_bytes(target_bytes),
            u32::from_ne_bytes(prop_bytes),
        ));
    }
    Ok(Some(pairs))
}
