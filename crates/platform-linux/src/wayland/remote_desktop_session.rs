//! D-Bus session lifecycle for `org.freedesktop.portal.RemoteDesktop`: capability probing,
//! session creation, keyboard device selection with restore tokens, and session closure tracking.

use std::collections::HashMap;
use std::time::Duration;

use dictation_types::{AppError, AppResult, ErrorKind, PermissionKind};
use futures_lite::StreamExt;
use futures_lite::future::poll_once;
use zbus::zvariant::{ObjectPath, Value};
use zbus::{AsyncDrop, Connection, MatchRule, MessageStream, message};

use crate::wayland::portal::{
    PORTAL_OBJECT_PATH, PORTAL_SESSION_INTERFACE, PortalEndpoint, REMOTE_DESKTOP_INTERFACE,
    RESPONSE_CANCELLED, RESPONSE_SUCCESS, call_portal_request, close_session_best_effort,
    extract_string_or_path, extract_u32, next_token, probe_u32_property,
};
use crate::wayland::token_store::RestoreTokenStore;

/// Bitmask value for keyboard devices in `RemoteDesktop.AvailableDeviceTypes` and `SelectDevices`.
const DEVICE_KEYBOARD: u32 = 1;
/// `persist_mode`: keep authorization for the lifetime of the running application.
const PERSIST_APPLICATION: u32 = 1;
/// `persist_mode`: persist authorization until explicitly revoked, issuing a `restore_token`.
const PERSIST_UNTIL_REVOKED: u32 = 2;
/// `RemoteDesktop` version that introduced `persist_mode` and `restore_token`.
const VERSION_WITH_PERSIST: u32 = 2;

/// Verifies that `org.freedesktop.portal.RemoteDesktop` exists and advertises keyboard support,
/// returning its interface version without creating a session or prompting the user.
pub(crate) fn probe_remote_desktop(endpoint: &PortalEndpoint, timeout: Duration) -> AppResult<u32> {
    let version = probe_u32_property(endpoint, REMOTE_DESKTOP_INTERFACE, "version", timeout)?;
    if version == 0 {
        return Err(AppError::unsupported(
            "desktop portal RemoteDesktop interface reported version 0",
        ));
    }
    let devices = probe_u32_property(
        endpoint,
        REMOTE_DESKTOP_INTERFACE,
        "AvailableDeviceTypes",
        timeout,
    )?;
    if (devices & DEVICE_KEYBOARD) == 0 {
        return Err(AppError::unsupported(
            "desktop portal RemoteDesktop does not support keyboard input",
        ));
    }
    Ok(version)
}

pub(crate) struct LiveSession {
    pub(crate) conn: Connection,
    pub(crate) handle: String,
    closed_stream: MessageStream,
}

impl LiveSession {
    pub(crate) async fn is_closed(&mut self) -> bool {
        if self.conn.is_closed() {
            return true;
        }
        loop {
            match poll_once(self.closed_stream.next()).await {
                None => return false,
                Some(None | Some(Err(_))) => return true,
                Some(Some(Ok(msg))) => {
                    if msg.header().path().map(|p| p.as_str()) == Some(self.handle.as_str()) {
                        return true;
                    }
                }
            }
        }
    }

    pub(crate) async fn close(self, destination: &str, timeout: Duration) {
        self.closed_stream.async_drop().await;
        close_session_best_effort(&self.conn, destination, &self.handle, timeout).await;
    }
}

pub(crate) async fn open_session(
    endpoint: &PortalEndpoint,
    portal_version: u32,
    token_store: &RestoreTokenStore,
    connect_timeout: Duration,
    auth_timeout: Duration,
) -> AppResult<LiveSession> {
    let conn = endpoint.connect(ErrorKind::TextInjection).await?;
    let handle = create_session(&conn, &endpoint.destination, connect_timeout).await?;

    let rule = MatchRule::builder()
        .msg_type(message::Type::Signal)
        .interface(PORTAL_SESSION_INTERFACE)
        .map_err(|err| AppError::internal(format!("invalid Session interface: {err}")))?
        .member("Closed")
        .map_err(|err| AppError::internal(format!("invalid Session Closed member: {err}")))?
        .path(handle.as_str())
        .map_err(|err| AppError::injection(format!("invalid portal session handle: {err}")))?
        .build();
    let closed_stream = match MessageStream::for_match_rule(rule, &conn, None).await {
        Ok(stream) => stream,
        Err(err) => {
            close_session_best_effort(&conn, &endpoint.destination, &handle, connect_timeout).await;
            return Err(AppError::injection(format!(
                "could not subscribe to RemoteDesktop Session::Closed: {err}"
            )));
        }
    };

    let existing_token = token_store.load().ok().flatten();
    if let Err(err) = select_keyboard_device(
        &conn,
        &endpoint.destination,
        &handle,
        portal_version,
        token_store.has_path(),
        existing_token.as_deref(),
        connect_timeout,
    )
    .await
    {
        closed_stream.async_drop().await;
        close_session_best_effort(&conn, &endpoint.destination, &handle, connect_timeout).await;
        return Err(err);
    }

    let new_token = match start_session(&conn, &endpoint.destination, &handle, auth_timeout).await {
        Ok(token) => token,
        Err(err) => {
            closed_stream.async_drop().await;
            close_session_best_effort(&conn, &endpoint.destination, &handle, connect_timeout).await;
            return Err(err);
        }
    };

    if let Some(token) = new_token {
        let _ = token_store.save(&token);
    }

    Ok(LiveSession {
        conn,
        handle,
        closed_stream,
    })
}

async fn create_session(
    conn: &Connection,
    destination: &str,
    timeout: Duration,
) -> AppResult<String> {
    let handle_token = next_token("rd_req");
    let session_token = next_token("rd_sess");
    let mut options: HashMap<&str, Value<'_>> = HashMap::new();
    options.insert("handle_token", Value::from(handle_token.as_str()));
    options.insert("session_handle_token", Value::from(session_token.as_str()));

    let body = (options,);
    let (code, results) = call_portal_request(
        conn,
        &handle_token,
        timeout,
        "RemoteDesktop.CreateSession",
        Some(PermissionKind::PortalRemoteInput),
        ErrorKind::TextInjection,
        || {
            conn.call_method(
                Some(destination),
                PORTAL_OBJECT_PATH,
                Some(REMOTE_DESKTOP_INTERFACE),
                "CreateSession",
                &body,
            )
        },
    )
    .await?;

    match code {
        RESPONSE_SUCCESS => extract_string_or_path(&results, "session_handle").ok_or_else(|| {
            AppError::injection("RemoteDesktop.CreateSession did not return a session_handle")
        }),
        RESPONSE_CANCELLED => Err(AppError::permission_denied(
            Some(PermissionKind::PortalRemoteInput),
            "RemoteDesktop session authorization was cancelled by the user",
        )),
        other => Err(AppError::injection(format!(
            "RemoteDesktop.CreateSession failed with portal response {other}"
        ))),
    }
}

async fn select_keyboard_device(
    conn: &Connection,
    destination: &str,
    session_handle: &str,
    portal_version: u32,
    persist_token: bool,
    existing_token: Option<&str>,
    timeout: Duration,
) -> AppResult<()> {
    let path = ObjectPath::try_from(session_handle)
        .map_err(|err| AppError::injection(format!("invalid portal session handle: {err}")))?;
    let handle_token = next_token("rd_sel");
    let mut options: HashMap<&str, Value<'_>> = HashMap::new();
    options.insert("handle_token", Value::from(handle_token.as_str()));
    options.insert("types", Value::from(DEVICE_KEYBOARD));
    if portal_version >= VERSION_WITH_PERSIST {
        let mode = if persist_token {
            PERSIST_UNTIL_REVOKED
        } else {
            PERSIST_APPLICATION
        };
        options.insert("persist_mode", Value::from(mode));
        if let Some(token) = existing_token {
            options.insert("restore_token", Value::from(token));
        }
    }

    let body = (path, options);
    let (code, _) = call_portal_request(
        conn,
        &handle_token,
        timeout,
        "RemoteDesktop.SelectDevices",
        Some(PermissionKind::PortalRemoteInput),
        ErrorKind::TextInjection,
        || {
            conn.call_method(
                Some(destination),
                PORTAL_OBJECT_PATH,
                Some(REMOTE_DESKTOP_INTERFACE),
                "SelectDevices",
                &body,
            )
        },
    )
    .await?;

    match code {
        RESPONSE_SUCCESS => Ok(()),
        RESPONSE_CANCELLED => Err(AppError::permission_denied(
            Some(PermissionKind::PortalRemoteInput),
            "RemoteDesktop keyboard device selection was cancelled by the user",
        )),
        other => Err(AppError::injection(format!(
            "RemoteDesktop.SelectDevices failed with portal response {other}"
        ))),
    }
}

async fn start_session(
    conn: &Connection,
    destination: &str,
    session_handle: &str,
    timeout: Duration,
) -> AppResult<Option<String>> {
    let path = ObjectPath::try_from(session_handle)
        .map_err(|err| AppError::injection(format!("invalid portal session handle: {err}")))?;
    let handle_token = next_token("rd_start");
    let mut options: HashMap<&str, Value<'_>> = HashMap::new();
    options.insert("handle_token", Value::from(handle_token.as_str()));

    let body = (path, "", options);
    let (code, results) = call_portal_request(
        conn,
        &handle_token,
        timeout,
        "RemoteDesktop.Start",
        Some(PermissionKind::PortalRemoteInput),
        ErrorKind::TextInjection,
        || {
            conn.call_method(
                Some(destination),
                PORTAL_OBJECT_PATH,
                Some(REMOTE_DESKTOP_INTERFACE),
                "Start",
                &body,
            )
        },
    )
    .await?;

    match code {
        RESPONSE_SUCCESS => {
            if let Some(devices) = extract_u32(&results, "devices")
                && (devices & DEVICE_KEYBOARD) == 0
            {
                return Err(AppError::permission_denied(
                    Some(PermissionKind::PortalRemoteInput),
                    "RemoteDesktop session did not grant keyboard input permission",
                ));
            }
            Ok(extract_string_or_path(&results, "restore_token"))
        }
        RESPONSE_CANCELLED => Err(AppError::permission_denied(
            Some(PermissionKind::PortalRemoteInput),
            "RemoteDesktop keyboard authorization was denied by the user",
        )),
        other => Err(AppError::injection(format!(
            "RemoteDesktop.Start failed with portal response {other}"
        ))),
    }
}
