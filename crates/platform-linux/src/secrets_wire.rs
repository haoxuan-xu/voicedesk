//! Low-level D-Bus transport helpers for Secret Service: session bus connection, bounded-time
//! calls, `plain` session lifecycle, `Prompt` completion waiting and error classification.

use std::time::{Duration, Instant};

use async_io::Timer;
use dictation_types::{AppError, AppResult};
use futures_lite::StreamExt;
use futures_lite::future::or;
use serde::Serialize;
use zbus::names::UniqueName;
use zbus::zvariant::{DynamicType, ObjectPath, OwnedObjectPath, OwnedValue, Value};
use zbus::{AsyncDrop, Connection, MatchRule, MessageStream, message};

use crate::secrets::{DEFAULT_COLLECTION_PATH, PLAIN_SESSION_ALGORITHM, SECRET_SERVICE_PATH};

const DBUS_DESTINATION: &str = "org.freedesktop.DBus";
const DBUS_PATH: &str = "/org/freedesktop/DBus";
const DBUS_INTERFACE: &str = "org.freedesktop.DBus";
const SERVICE_INTERFACE: &str = "org.freedesktop.Secret.Service";
const SESSION_INTERFACE: &str = "org.freedesktop.Secret.Session";
const PROMPT_INTERFACE: &str = "org.freedesktop.Secret.Prompt";

const ERR_IS_LOCKED: &str = "org.freedesktop.Secret.Error.IsLocked";
const ERR_NO_SUCH_OBJECT: &str = "org.freedesktop.Secret.Error.NoSuchObject";
const ERR_SERVICE_UNKNOWN: &str = "org.freedesktop.DBus.Error.ServiceUnknown";
const ERR_NAME_HAS_NO_OWNER: &str = "org.freedesktop.DBus.Error.NameHasNoOwner";
const ERR_UNKNOWN_OBJECT: &str = "org.freedesktop.DBus.Error.UnknownObject";

pub(crate) async fn connect_bus(
    bus_address: Option<&str>,
    timeout: Duration,
) -> AppResult<Connection> {
    with_timeout(timeout, "connecting to D-Bus session bus", async {
        let result = match bus_address {
            Some(address) => {
                zbus::connection::Builder::address(address)
                    .map_err(|err| {
                        AppError::secret(format!("invalid Secret Service D-Bus address: {err}"))
                    })?
                    .build()
                    .await
            }
            None => Connection::session().await,
        };
        result.map_err(|err| {
            AppError::secret(format!(
                "could not connect to the D-Bus session bus for Secret Service: {err}"
            ))
        })
    })
    .await
}

pub(crate) async fn with_timeout<T, F>(timeout: Duration, what: &str, fut: F) -> AppResult<T>
where
    F: std::future::Future<Output = AppResult<T>>,
{
    or(fut, async {
        Timer::after(timeout).await;
        Err(AppError::secret(format!("{what} timed out")))
    })
    .await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn call_method_timeout<B: Serialize + DynamicType>(
    conn: &Connection,
    destination: &str,
    path: ObjectPath<'_>,
    interface: &str,
    method: &str,
    body: &B,
    timeout: Duration,
    what: &str,
) -> Result<zbus::Message, zbus::Error> {
    or(
        conn.call_method(Some(destination), path, Some(interface), method, body),
        async {
            Timer::after(timeout).await;
            Err(zbus::Error::Failure(format!("{what} timed out")))
        },
    )
    .await
}

pub(crate) async fn open_plain_session(
    conn: &Connection,
    destination: &str,
    timeout: Duration,
) -> AppResult<OwnedObjectPath> {
    let service_path = ObjectPath::from_static_str_unchecked(SECRET_SERVICE_PATH);
    let reply = call_method_timeout(
        conn,
        destination,
        service_path,
        SERVICE_INTERFACE,
        "OpenSession",
        &(PLAIN_SESSION_ALGORITHM, Value::from("")),
        timeout,
        "opening Secret Service session",
    )
    .await
    .map_err(|err| map_dbus_error(destination, "open session", SECRET_SERVICE_PATH, &err))?;
    let (_output, session_path): (OwnedValue, OwnedObjectPath) =
        reply.body().deserialize().map_err(|err| {
            AppError::secret(format!(
                "Secret Service OpenSession returned malformed reply: {err}"
            ))
        })?;
    Ok(session_path)
}

pub(crate) async fn close_session_best_effort(
    conn: &Connection,
    destination: &str,
    session_path: &OwnedObjectPath,
    timeout: Duration,
) {
    let _ = call_method_timeout(
        conn,
        destination,
        session_path.as_ref(),
        SESSION_INTERFACE,
        "Close",
        &(),
        timeout,
        "closing Secret Service session",
    )
    .await;
}

/// Runs a Secret Service `Prompt` object to completion.
///
/// Subscribes to `Prompt::Completed` before invoking `Prompt("")` so fast completions cannot race
/// ahead of signal registration. Returns an `ErrorKind::SecretStore` error when the user cancels
/// (`dismissed == true`), when waiting times out (after best-effort `Dismiss`), or on D-Bus
/// failure.
pub(crate) async fn run_prompt(
    conn: &Connection,
    destination: &str,
    prompt_path: &str,
    operation: &str,
    dbus_timeout: Duration,
    prompt_timeout: Duration,
) -> AppResult<OwnedValue> {
    let obj = object_path(prompt_path)?;
    let owner = resolve_name_owner(conn, destination, dbus_timeout).await?;
    let rule = MatchRule::builder()
        .msg_type(message::Type::Signal)
        .sender(owner.as_str())
        .map_err(|err| AppError::secret(format!("invalid Prompt sender rule: {err}")))?
        .interface(PROMPT_INTERFACE)
        .map_err(|err| AppError::secret(format!("invalid Prompt interface rule: {err}")))?
        .member("Completed")
        .map_err(|err| AppError::secret(format!("invalid Prompt Completed rule: {err}")))?
        .path(prompt_path)
        .map_err(|err| AppError::secret(format!("invalid Prompt object path: {err}")))?
        .build();

    let mut stream = MessageStream::for_match_rule(rule, conn, None)
        .await
        .map_err(|err| {
            AppError::secret(format!(
                "could not subscribe to Secret Service {operation} prompt: {err}"
            ))
        })?;

    let trigger = call_method_timeout(
        conn,
        destination,
        obj.clone(),
        PROMPT_INTERFACE,
        "Prompt",
        &("",),
        dbus_timeout,
        "starting Secret Service prompt",
    )
    .await
    .map_err(|err| map_dbus_error(destination, operation, prompt_path, &err));
    if let Err(err) = trigger {
        stream.async_drop().await;
        return Err(err);
    }

    let deadline = Instant::now() + prompt_timeout;
    let outcome = wait_for_completed(&mut stream, &owner, prompt_path, deadline, operation).await;
    stream.async_drop().await;

    match outcome {
        Ok((true, _)) => Err(AppError::secret(format!(
            "Secret Service {operation} prompt was cancelled by the user"
        ))),
        Ok((false, result)) => Ok(result),
        Err(PromptWaitError::Timeout) => {
            dismiss_best_effort(conn, destination, &obj, dbus_timeout).await;
            Err(AppError::secret(format!(
                "Secret Service {operation} prompt timed out"
            )))
        }
        Err(PromptWaitError::Failed(err)) => Err(err),
    }
}

async fn resolve_name_owner(
    conn: &Connection,
    destination: &str,
    timeout: Duration,
) -> AppResult<String> {
    if UniqueName::try_from(destination).is_ok() {
        return Ok(destination.to_owned());
    }
    let dbus_path = ObjectPath::from_static_str_unchecked(DBUS_PATH);
    let reply = call_method_timeout(
        conn,
        DBUS_DESTINATION,
        dbus_path,
        DBUS_INTERFACE,
        "GetNameOwner",
        &(destination,),
        timeout,
        "resolving Secret Service D-Bus owner",
    )
    .await
    .map_err(|err| map_dbus_error(destination, "resolve owner", DBUS_PATH, &err))?;
    reply.body().deserialize().map_err(|err| {
        AppError::secret(format!(
            "D-Bus GetNameOwner returned malformed reply: {err}"
        ))
    })
}

enum PromptWaitError {
    Timeout,
    Failed(AppError),
}

async fn wait_for_completed(
    stream: &mut MessageStream,
    expected_sender: &str,
    prompt_path: &str,
    deadline: Instant,
    operation: &str,
) -> Result<(bool, OwnedValue), PromptWaitError> {
    loop {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return Err(PromptWaitError::Timeout);
        };
        let next = or(async { Some(stream.next().await) }, async {
            Timer::after(remaining).await;
            None
        })
        .await;
        match next {
            None => return Err(PromptWaitError::Timeout),
            Some(None) => {
                return Err(PromptWaitError::Failed(AppError::secret(format!(
                    "D-Bus connection closed while waiting for Secret Service {operation} prompt"
                ))));
            }
            Some(Some(Err(err))) => {
                return Err(PromptWaitError::Failed(AppError::secret(format!(
                    "D-Bus error while waiting for Secret Service {operation} prompt: {err}"
                ))));
            }
            Some(Some(Ok(msg))) => {
                let path_matches = msg.header().path().map(|p| p.as_str()) == Some(prompt_path);
                let sender_matches =
                    msg.header().sender().map(|s| s.as_str()) == Some(expected_sender);
                if path_matches && sender_matches {
                    return msg.body().deserialize().map_err(|err| {
                        PromptWaitError::Failed(AppError::secret(format!(
                            "malformed Secret Service Prompt Completed signal: {err}"
                        )))
                    });
                }
            }
        }
    }
}

async fn dismiss_best_effort(
    conn: &Connection,
    destination: &str,
    prompt_path: &ObjectPath<'_>,
    timeout: Duration,
) {
    let _ = call_method_timeout(
        conn,
        destination,
        prompt_path.clone(),
        PROMPT_INTERFACE,
        "Dismiss",
        &(),
        timeout,
        "dismissing Secret Service prompt",
    )
    .await;
}

pub(crate) fn object_path(path: &str) -> AppResult<ObjectPath<'_>> {
    ObjectPath::try_from(path).map_err(|err| {
        AppError::secret(format!("invalid Secret Service object path {path}: {err}"))
    })
}

pub(crate) fn unwrap_bool(mut value: &Value<'_>) -> Option<bool> {
    while let Value::Value(inner) = value {
        value = inner;
    }
    match value {
        Value::Bool(flag) => Some(*flag),
        _ => None,
    }
}

pub(crate) fn is_locked_error(err: &zbus::Error) -> bool {
    matches!(err, zbus::Error::MethodError(name, _, _) if name.as_str() == ERR_IS_LOCKED)
}

pub(crate) fn map_dbus_error(
    destination: &str,
    operation: &str,
    path: &str,
    err: &zbus::Error,
) -> AppError {
    if matches!(
        err,
        zbus::Error::MethodError(name, _, _)
            if matches!(name.as_str(), ERR_SERVICE_UNKNOWN | ERR_NAME_HAS_NO_OWNER)
    ) {
        return AppError::secret(format!(
            "Secret Service ({destination}) is not available on the D-Bus session bus: {err}"
        ));
    }
    if matches!(
        err,
        zbus::Error::MethodError(name, _, _)
            if matches!(name.as_str(), ERR_UNKNOWN_OBJECT | ERR_NO_SUCH_OBJECT)
    ) && path == DEFAULT_COLLECTION_PATH
    {
        return AppError::secret(format!(
            "default Secret Service collection ({DEFAULT_COLLECTION_PATH}) is not available: {err}"
        ));
    }
    AppError::secret(format!("Secret Service {operation} failed: {err}"))
}
