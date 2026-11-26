//! Synthetic keyboard input via `org.freedesktop.portal.RemoteDesktop`.
//!
//! Sessions are created lazily on the first keystroke so constructing an injector never shows an
//! authorization dialog. When a restore token path is configured and the portal supports v2
//! persistence, the token returned by `Start` is persisted and replayed in `SelectDevices` to
//! avoid re-prompting across launches.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use dictation_types::{AppError, AppResult, ErrorKind, PasteShortcut, PermissionKind};
use futures_lite::future::block_on;
use zbus::Connection;
use zbus::zvariant::{ObjectPath, Value};

use crate::config::WaylandTuning;
use crate::insertion_parts::Keyboard;
use crate::keysym::{self, paste_keysym_chord, text_to_keysyms};
use crate::wayland::portal::{
    PORTAL_OBJECT_PATH, PortalEndpoint, REMOTE_DESKTOP_INTERFACE, map_call_error, with_timeout,
};
use crate::wayland::remote_desktop_session::{LiveSession, open_session};
use crate::wayland::token_store::RestoreTokenStore;

pub(crate) use crate::wayland::remote_desktop_session::probe_remote_desktop;

/// Key release state passed to `NotifyKeyboardKeysym`.
const KEY_RELEASED: u32 = 0;
/// Key press state passed to `NotifyKeyboardKeysym`.
const KEY_PRESSED: u32 = 1;

pub(crate) type ForegroundIsSelf = Arc<dyn Fn() -> bool + Send + Sync>;

/// [`Keyboard`] implementation backed by `org.freedesktop.portal.RemoteDesktop`.
pub(crate) struct RemoteDesktopKeyboard {
    endpoint: PortalEndpoint,
    portal_version: u32,
    token_store: RestoreTokenStore,
    tuning: WaylandTuning,
    session: Arc<Mutex<Option<LiveSession>>>,
    foreground_is_self: Arc<Mutex<Option<ForegroundIsSelf>>>,
}

impl RemoteDesktopKeyboard {
    pub(crate) fn new(
        endpoint: PortalEndpoint,
        portal_version: u32,
        token_store: RestoreTokenStore,
        tuning: WaylandTuning,
        foreground_is_self: Arc<Mutex<Option<ForegroundIsSelf>>>,
    ) -> Self {
        Self {
            endpoint,
            portal_version,
            token_store,
            tuning,
            session: Arc::new(Mutex::new(None)),
            foreground_is_self,
        }
    }

    fn connect_timeout(&self) -> Duration {
        Duration::from_millis(self.tuning.portal_connect_timeout_ms)
    }

    fn auth_timeout(&self) -> Duration {
        Duration::from_millis(self.tuning.portal_authorization_timeout_ms)
    }

    fn with_session<F>(&self, action: F) -> AppResult<()>
    where
        F: FnOnce(&Connection, &str) -> AppResult<()>,
    {
        let mut guard = self.session.lock().unwrap_or_else(PoisonError::into_inner);
        let needs_open = match guard.as_mut() {
            Some(live) => block_on(live.is_closed()),
            None => true,
        };
        if needs_open {
            if let Some(old) = guard.take() {
                block_on(old.close(&self.endpoint.destination, self.connect_timeout()));
            }
            let opened = block_on(open_session(
                &self.endpoint,
                self.portal_version,
                &self.token_store,
                self.connect_timeout(),
                self.auth_timeout(),
            ))?;
            *guard = Some(opened);
        }

        let live = guard.as_ref().expect("session was just ensured");
        let result = action(&live.conn, &live.handle);
        if result.is_err()
            && let Some(stale) = guard.take()
        {
            block_on(stale.close(&self.endpoint.destination, self.connect_timeout()));
        }
        result
    }

    fn notify_keysym(
        &self,
        conn: &Connection,
        session_handle: &str,
        sym: u32,
        pressed: bool,
    ) -> AppResult<()> {
        let sym_i32 = i32::try_from(sym)
            .map_err(|_| AppError::injection(format!("keysym 0x{sym:X} overflows i32")))?;
        let state = if pressed { KEY_PRESSED } else { KEY_RELEASED };
        let path = ObjectPath::try_from(session_handle)
            .map_err(|err| AppError::injection(format!("invalid portal session handle: {err}")))?;
        let options: HashMap<&str, Value<'_>> = HashMap::new();
        let body = (path, options, sym_i32, state);
        let destination = self.endpoint.destination.as_str();
        block_on(with_timeout(
            self.connect_timeout(),
            "RemoteDesktop.NotifyKeyboardKeysym",
            async {
                conn.call_method(
                    Some(destination),
                    PORTAL_OBJECT_PATH,
                    Some(REMOTE_DESKTOP_INTERFACE),
                    "NotifyKeyboardKeysym",
                    &body,
                )
                .await
                .map(|_| ())
                .map_err(|err| {
                    map_call_error(
                        &err,
                        "RemoteDesktop.NotifyKeyboardKeysym",
                        Some(PermissionKind::PortalRemoteInput),
                        ErrorKind::TextInjection,
                    )
                })
            },
        ))
    }

    fn tap_keysym(&self, conn: &Connection, session_handle: &str, sym: u32) -> AppResult<()> {
        self.notify_keysym(conn, session_handle, sym, true)?;
        self.notify_keysym(conn, session_handle, sym, false)
    }
}

impl Keyboard for RemoteDesktopKeyboard {
    fn goes_to_self(&self) -> bool {
        let check = self
            .foreground_is_self
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        check.is_some_and(|check| check())
    }

    fn paste(&self, shortcut: PasteShortcut) -> AppResult<()> {
        let chord = paste_keysym_chord(shortcut);
        let mod_delay = Duration::from_millis(self.tuning.paste_modifier_delay_ms);
        self.with_session(|conn, session_handle| {
            let mut pressed = Vec::with_capacity(chord.modifiers.len());
            let mut tap = Ok(());
            for &modifier in chord.modifiers {
                if let Err(err) = self.notify_keysym(conn, session_handle, modifier, true) {
                    tap = Err(err);
                    break;
                }
                pressed.push(modifier);
            }
            if tap.is_ok() {
                if !mod_delay.is_zero() {
                    thread::sleep(mod_delay);
                }
                tap = self.tap_keysym(conn, session_handle, chord.key);
                if !mod_delay.is_zero() {
                    thread::sleep(mod_delay);
                }
            }
            let mut release = Ok(());
            for &modifier in pressed.iter().rev() {
                if let Err(err) = self.notify_keysym(conn, session_handle, modifier, false)
                    && release.is_ok()
                {
                    release = Err(err);
                }
            }
            tap?;
            release
        })
    }

    fn backspace(&self) -> AppResult<()> {
        self.with_session(|conn, session_handle| {
            self.tap_keysym(conn, session_handle, keysym::BACKSPACE)
        })
    }

    fn type_text(&self, text: &str, key_interval: Duration) -> AppResult<()> {
        if text.is_empty() {
            return Ok(());
        }
        let symbols = text_to_keysyms(text);
        if symbols.is_empty() {
            return Ok(());
        }
        self.with_session(|conn, session_handle| {
            for (index, &sym) in symbols.iter().enumerate() {
                if index > 0 && !key_interval.is_zero() {
                    thread::sleep(key_interval);
                }
                self.tap_keysym(conn, session_handle, sym)?;
            }
            Ok(())
        })
    }
}

impl Drop for RemoteDesktopKeyboard {
    fn drop(&mut self) {
        if let Some(live) = self
            .session
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            block_on(live.close(&self.endpoint.destination, self.connect_timeout()));
        }
    }
}
