//! Shared D-Bus primitives for XDG desktop portals (`Request`, `Session`, property probing,
//! handle-token generation and bounded-time signal waiting).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use async_io::Timer;
use dictation_types::{AppError, AppResult, ErrorKind, PermissionKind};
use futures_lite::StreamExt;
use futures_lite::future::{block_on, or};
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};
use zbus::{AsyncDrop, Connection, MatchRule, MessageStream, message};

pub(crate) const DEFAULT_PORTAL_DESTINATION: &str = "org.freedesktop.portal.Desktop";
pub(crate) const PORTAL_OBJECT_PATH: &str = "/org/freedesktop/portal/desktop";
pub(crate) const DBUS_PROPERTIES_INTERFACE: &str = "org.freedesktop.DBus.Properties";
pub(crate) const PORTAL_REQUEST_INTERFACE: &str = "org.freedesktop.portal.Request";
pub(crate) const PORTAL_SESSION_INTERFACE: &str = "org.freedesktop.portal.Session";
pub(crate) const GLOBAL_SHORTCUTS_INTERFACE: &str = "org.freedesktop.portal.GlobalShortcuts";
pub(crate) const REMOTE_DESKTOP_INTERFACE: &str = "org.freedesktop.portal.RemoteDesktop";

/// Standard XDG desktop portal `Request::Response` status codes.
pub(crate) const RESPONSE_SUCCESS: u32 = 0;
pub(crate) const RESPONSE_CANCELLED: u32 = 1;

static NEXT_TOKEN_ID: AtomicU64 = AtomicU64::new(1);

/// Identifies the D-Bus bus address (session bus when `None`) and destination service name of a
/// desktop portal. Production uses `org.freedesktop.portal.Desktop` on the session bus; tests
/// may point at a private bus and mock destination.
#[derive(Debug, Clone)]
pub(crate) struct PortalEndpoint {
    pub(crate) bus_address: Option<String>,
    pub(crate) destination: String,
}

impl PortalEndpoint {
    pub(crate) fn default_desktop() -> Self {
        Self {
            bus_address: None,
            destination: DEFAULT_PORTAL_DESTINATION.to_owned(),
        }
    }

    pub(crate) fn custom(bus_address: Option<String>, destination: impl Into<String>) -> Self {
        Self {
            bus_address,
            destination: destination.into(),
        }
    }

    pub(crate) async fn connect(&self, failure_kind: ErrorKind) -> AppResult<Connection> {
        let result = match &self.bus_address {
            Some(address) => {
                zbus::connection::Builder::address(address.as_str())
                    .map_err(|err| AppError::validation(format!("invalid D-Bus address: {err}")))?
                    .build()
                    .await
            }
            None => Connection::session().await,
        };
        result.map_err(|err| {
            AppError::new(
                failure_kind,
                format!("could not connect to the D-Bus session bus: {err}"),
            )
        })
    }
}

pub(crate) fn next_token(prefix: &str) -> String {
    let seq = NEXT_TOKEN_ID.fetch_add(1, Ordering::Relaxed);
    format!("voicedeck_{prefix}_{}_{}", std::process::id(), seq)
}

pub(crate) fn sender_path_segment(conn: &Connection) -> AppResult<String> {
    let unique = conn.unique_name().ok_or_else(|| {
        AppError::internal("D-Bus connection has no unique name assigned by the session bus")
    })?;
    let trimmed = unique.as_str().trim_start_matches(':');
    Ok(trimmed.replace('.', "_"))
}

pub(crate) fn expected_request_path(conn: &Connection, handle_token: &str) -> AppResult<String> {
    let sender = sender_path_segment(conn)?;
    Ok(format!(
        "/org/freedesktop/portal/desktop/request/{sender}/{handle_token}"
    ))
}

pub(crate) async fn with_timeout<T, F>(timeout: Duration, what: &str, fut: F) -> AppResult<T>
where
    F: std::future::Future<Output = AppResult<T>>,
{
    or(fut, async {
        Timer::after(timeout).await;
        Err(AppError::timeout(format!("{what} timed out")))
    })
    .await
}

/// Probes a `u32` D-Bus property on `/org/freedesktop/portal/desktop` synchronously.
///
/// Returns `ErrorKind::Unsupported` when the session bus, portal service, interface or property
/// is absent.
pub(crate) fn probe_u32_property(
    endpoint: &PortalEndpoint,
    interface: &str,
    property: &str,
    timeout: Duration,
) -> AppResult<u32> {
    block_on(with_timeout(
        timeout,
        &format!("probing {interface}.{property}"),
        async {
            let conn = endpoint.connect(ErrorKind::Unsupported).await?;
            let reply = conn
                .call_method(
                    Some(endpoint.destination.as_str()),
                    PORTAL_OBJECT_PATH,
                    Some(DBUS_PROPERTIES_INTERFACE),
                    "Get",
                    &(interface, property),
                )
                .await
                .map_err(|err| map_probe_error(&err, interface))?;
            let value: OwnedValue = reply.body().deserialize().map_err(|err| {
                AppError::unsupported(format!(
                    "desktop portal returned an invalid value for {interface}.{property}: {err}"
                ))
            })?;
            unwrap_u32(&value).ok_or_else(|| {
                AppError::unsupported(format!(
                    "desktop portal property {interface}.{property} is not a u32"
                ))
            })
        },
    ))
}

/// Invokes a portal method returning a `Request` object path, subscribing to `Request::Response`
/// before issuing the call so fast responses cannot race ahead of subscription.
pub(crate) async fn call_portal_request<F, Fut>(
    conn: &Connection,
    handle_token: &str,
    timeout: Duration,
    what: &str,
    denied_permission: Option<PermissionKind>,
    fallback_kind: ErrorKind,
    invoke: F,
) -> AppResult<(u32, HashMap<String, OwnedValue>)>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = zbus::Result<zbus::Message>>,
{
    let expected_path = expected_request_path(conn, handle_token)?;
    let rule = MatchRule::builder()
        .msg_type(message::Type::Signal)
        .interface(PORTAL_REQUEST_INTERFACE)
        .map_err(|err| AppError::internal(format!("invalid portal Request interface: {err}")))?
        .member("Response")
        .map_err(|err| AppError::internal(format!("invalid portal Response member: {err}")))?
        .path(expected_path.as_str())
        .map_err(|err| AppError::internal(format!("invalid portal request path: {err}")))?
        .build();

    let mut stream = MessageStream::for_match_rule(rule, conn, None)
        .await
        .map_err(|err| {
            AppError::new(
                fallback_kind.clone(),
                format!("{what} subscribe failed: {err}"),
            )
        })?;

    let deadline = Instant::now() + timeout;
    let reply = match with_timeout(timeout, what, async {
        invoke()
            .await
            .map_err(|err| map_call_error(&err, what, denied_permission, fallback_kind.clone()))
    })
    .await
    {
        Ok(reply) => reply,
        Err(err) => {
            stream.async_drop().await;
            return Err(err);
        }
    };

    let actual_path: OwnedObjectPath = match reply.body().deserialize() {
        Ok(path) => path,
        Err(err) => {
            stream.async_drop().await;
            return Err(AppError::new(
                fallback_kind,
                format!("{what} did not return a request path: {err}"),
            ));
        }
    };

    let response = if actual_path.as_str() == expected_path {
        wait_for_response(&mut stream, &expected_path, deadline, what, &fallback_kind).await
    } else {
        let actual_rule = MatchRule::builder()
            .msg_type(message::Type::Signal)
            .interface(PORTAL_REQUEST_INTERFACE)
            .map_err(|err| AppError::internal(format!("invalid portal Request interface: {err}")))?
            .member("Response")
            .map_err(|err| AppError::internal(format!("invalid portal Response member: {err}")))?
            .path(actual_path.as_str())
            .map_err(|err| AppError::internal(format!("invalid portal request path: {err}")))?
            .build();
        let mut alt_stream = MessageStream::for_match_rule(actual_rule, conn, None)
            .await
            .map_err(|err| {
                AppError::new(
                    fallback_kind.clone(),
                    format!("{what} subscribe failed: {err}"),
                )
            })?;
        let res = wait_for_response(
            &mut alt_stream,
            actual_path.as_str(),
            deadline,
            what,
            &fallback_kind,
        )
        .await;
        alt_stream.async_drop().await;
        res
    };

    stream.async_drop().await;
    response
}

async fn wait_for_response(
    stream: &mut MessageStream,
    expected_path: &str,
    deadline: Instant,
    what: &str,
    fallback_kind: &ErrorKind,
) -> AppResult<(u32, HashMap<String, OwnedValue>)> {
    loop {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return Err(AppError::timeout(format!("{what} timed out")));
        };
        let next = or(async { Some(stream.next().await) }, async {
            Timer::after(remaining).await;
            None
        })
        .await;
        match next {
            None => return Err(AppError::timeout(format!("{what} timed out"))),
            Some(None) => {
                return Err(AppError::new(
                    fallback_kind.clone(),
                    format!("D-Bus connection closed while waiting for {what}"),
                ));
            }
            Some(Some(Err(err))) => {
                return Err(AppError::new(
                    fallback_kind.clone(),
                    format!("D-Bus error while waiting for {what}: {err}"),
                ));
            }
            Some(Some(Ok(msg))) => {
                if msg.header().path().map(|p| p.as_str()) == Some(expected_path) {
                    return msg.body().deserialize().map_err(|err| {
                        AppError::new(
                            fallback_kind.clone(),
                            format!("malformed portal Response for {what}: {err}"),
                        )
                    });
                }
            }
        }
    }
}

pub(crate) async fn close_session_best_effort(
    conn: &Connection,
    destination: &str,
    session_handle: &str,
    timeout: Duration,
) {
    let Ok(path) = ObjectPath::try_from(session_handle) else {
        return;
    };
    let _ = with_timeout(timeout, "closing portal session", async {
        let _ = conn
            .call_method(
                Some(destination),
                path,
                Some(PORTAL_SESSION_INTERFACE),
                "Close",
                &(),
            )
            .await;
        Ok(())
    })
    .await;
}

pub(crate) fn unwrap_u32(mut value: &Value<'_>) -> Option<u32> {
    while let Value::Value(inner) = value {
        value = inner;
    }
    match value {
        Value::U32(n) => Some(*n),
        _ => None,
    }
}

pub(crate) fn extract_u32(map: &HashMap<String, OwnedValue>, key: &str) -> Option<u32> {
    let value: &Value<'_> = map.get(key)?;
    unwrap_u32(value)
}

pub(crate) fn extract_string_or_path(
    map: &HashMap<String, OwnedValue>,
    key: &str,
) -> Option<String> {
    let mut value: &Value<'_> = map.get(key)?;
    while let Value::Value(inner) = value {
        value = inner;
    }
    match value {
        Value::Str(text) => Some(text.as_str().to_owned()),
        Value::ObjectPath(path) => Some(path.as_str().to_owned()),
        _ => None,
    }
}

pub(crate) fn is_dbus_access_denied(err: &zbus::Error) -> bool {
    matches!(
        err,
        zbus::Error::MethodError(name, _, _)
            if matches!(
                name.as_str(),
                "org.freedesktop.DBus.Error.AccessDenied"
                    | "org.freedesktop.portal.Error.NotAllowed"
            )
    )
}

fn is_dbus_missing_portal(err: &zbus::Error) -> bool {
    matches!(
        err,
        zbus::Error::MethodError(name, _, _)
            if matches!(
                name.as_str(),
                "org.freedesktop.DBus.Error.ServiceUnknown"
                    | "org.freedesktop.DBus.Error.NameHasNoOwner"
                    | "org.freedesktop.DBus.Error.UnknownObject"
                    | "org.freedesktop.DBus.Error.UnknownInterface"
                    | "org.freedesktop.DBus.Error.UnknownProperty"
                    | "org.freedesktop.DBus.Error.UnknownMethod"
                    | "org.freedesktop.DBus.Error.InvalidArgs"
            )
    )
}

fn map_probe_error(err: &zbus::Error, interface: &str) -> AppError {
    if is_dbus_missing_portal(err) {
        return AppError::unsupported(format!(
            "desktop portal interface {interface} is not available: {err}"
        ));
    }
    AppError::unsupported(format!(
        "desktop portal interface {interface} could not be queried: {err}"
    ))
}

/// Maps runtime portal D-Bus method errors after availability probing has already succeeded.
///
/// Never returns `ErrorKind::Unsupported`: transient portal restarts or argument errors must stay
/// recoverable rather than permanently stopping shortcut auto-recovery.
pub(crate) fn map_call_error(
    err: &zbus::Error,
    what: &str,
    denied_permission: Option<PermissionKind>,
    fallback_kind: ErrorKind,
) -> AppError {
    if is_dbus_access_denied(err) {
        return AppError::permission_denied(denied_permission, format!("{what} was denied: {err}"));
    }
    AppError::new(fallback_kind, format!("{what} failed: {err}"))
}
