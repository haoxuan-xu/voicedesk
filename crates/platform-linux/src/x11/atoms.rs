//! Interned X11 selection atoms and bidirectional atom-name cache.

use std::collections::HashMap;

use dictation_types::{AppError, AppResult};
use x11rb::errors::ReplyError;
use x11rb::protocol::xproto::{self, Atom, AtomEnum, ConnectionExt as _};
use x11rb::rust_connection::RustConnection;

use crate::clipboard_contents::PASSWORD_MANAGER_HINT_TARGET;

/// Pre-interned X11 atoms used by ICCCM `CLIPBOARD` selection ownership and reading.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ClipboardAtoms {
    pub clipboard: Atom,
    pub targets: Atom,
    pub timestamp: Atom,
    pub multiple: Atom,
    pub atom_pair: Atom,
    pub incr: Atom,
    pub utf8_string: Atom,
    pub text_plain_utf8: Atom,
    pub text_plain: Atom,
    pub text: Atom,
    pub string: Atom,
    pub atom: Atom,
    pub integer: Atom,
    pub password_hint: Atom,
    pub selection_prop: Atom,
    pub timestamp_prop: Atom,
}

impl ClipboardAtoms {
    pub(crate) fn intern(conn: &RustConnection) -> AppResult<Self> {
        let req = |name: &str| -> AppResult<_> {
            conn.intern_atom(false, name.as_bytes()).map_err(|err| {
                AppError::injection(format!("could not intern X11 atom {name}: {err}"))
            })
        };
        let clipboard_c = req("CLIPBOARD")?;
        let targets_c = req("TARGETS")?;
        let timestamp_c = req("TIMESTAMP")?;
        let multiple_c = req("MULTIPLE")?;
        let atom_pair_c = req("ATOM_PAIR")?;
        let incr_c = req("INCR")?;
        let utf8_string_c = req("UTF8_STRING")?;
        let text_plain_utf8_c = req("text/plain;charset=utf-8")?;
        let text_plain_c = req("text/plain")?;
        let text_c = req("TEXT")?;
        let password_hint_c = req(PASSWORD_MANAGER_HINT_TARGET)?;
        let selection_prop_c = req("VOICEDECK_CLIPBOARD_SELECTION")?;
        let timestamp_prop_c = req("VOICEDECK_CLIPBOARD_TIMESTAMP")?;

        let take = |cookie: x11rb::cookie::Cookie<'_, RustConnection, xproto::InternAtomReply>,
                    name: &str|
         -> AppResult<Atom> {
            cookie
                .reply()
                .map(|r| r.atom)
                .map_err(|err| AppError::injection(format!("X11 intern atom {name} failed: {err}")))
        };

        Ok(Self {
            clipboard: take(clipboard_c, "CLIPBOARD")?,
            targets: take(targets_c, "TARGETS")?,
            timestamp: take(timestamp_c, "TIMESTAMP")?,
            multiple: take(multiple_c, "MULTIPLE")?,
            atom_pair: take(atom_pair_c, "ATOM_PAIR")?,
            incr: take(incr_c, "INCR")?,
            utf8_string: take(utf8_string_c, "UTF8_STRING")?,
            text_plain_utf8: take(text_plain_utf8_c, "text/plain;charset=utf-8")?,
            text_plain: take(text_plain_c, "text/plain")?,
            text: take(text_c, "TEXT")?,
            string: Atom::from(AtomEnum::STRING),
            atom: Atom::from(AtomEnum::ATOM),
            integer: Atom::from(AtomEnum::INTEGER),
            password_hint: take(password_hint_c, PASSWORD_MANAGER_HINT_TARGET)?,
            selection_prop: take(selection_prop_c, "VOICEDECK_CLIPBOARD_SELECTION")?,
            timestamp_prop: take(timestamp_prop_c, "VOICEDECK_CLIPBOARD_TIMESTAMP")?,
        })
    }

    pub(crate) fn offered_text_targets(&self, transient: bool) -> Vec<Atom> {
        let mut list = vec![
            self.targets,
            self.timestamp,
            self.multiple,
            self.utf8_string,
            self.text_plain_utf8,
            self.text_plain,
            self.string,
            self.text,
        ];
        if transient {
            list.push(self.password_hint);
        }
        list
    }
}

/// Caches `InternAtom` and `GetAtomName` round trips for the lifetime of the clipboard thread.
#[derive(Default)]
pub(crate) struct AtomCache {
    by_atom: HashMap<Atom, String>,
    by_name: HashMap<String, Atom>,
}

impl AtomCache {
    pub(crate) fn intern(&mut self, conn: &RustConnection, name: &str) -> Result<Atom, ReplyError> {
        if let Some(&atom) = self.by_name.get(name) {
            return Ok(atom);
        }
        let atom = conn.intern_atom(false, name.as_bytes())?.reply()?.atom;
        self.by_name.insert(name.to_owned(), atom);
        self.by_atom.insert(atom, name.to_owned());
        Ok(atom)
    }

    pub(crate) fn name_of(
        &mut self,
        conn: &RustConnection,
        atom: Atom,
    ) -> Result<String, ReplyError> {
        if let Some(name) = self.by_atom.get(&atom) {
            return Ok(name.clone());
        }
        let reply = conn.get_atom_name(atom)?.reply()?;
        let name = String::from_utf8_lossy(&reply.name).into_owned();
        self.by_atom.insert(atom, name.clone());
        self.by_name.insert(name.clone(), atom);
        Ok(name)
    }
}
