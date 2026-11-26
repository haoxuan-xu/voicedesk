//! D-Bus protocol calls and signal decoding for `org.freedesktop.portal.GlobalShortcuts`.

use std::collections::HashMap;
use std::time::Duration;

use dictation_types::{AppError, AppResult, ErrorKind, PermissionKind};
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};
use zbus::{Connection, MatchRule, MessageStream, message};

use crate::clock::now_ms;
use crate::wayland::hotkeys::Shared;
use crate::wayland::portal::{
    GLOBAL_SHORTCUTS_INTERFACE, PORTAL_OBJECT_PATH, PORTAL_SESSION_INTERFACE, PortalEndpoint,
    RESPONSE_CANCELLED, RESPONSE_SUCCESS, call_portal_request, extract_string_or_path, next_token,
    probe_u32_property,
};
use crate::wayland::trigger::{BindSpec, PortalShortcutUpdate};

pub(crate) fn probe_global_shortcuts(
    endpoint: &PortalEndpoint,
    timeout: Duration,
) -> AppResult<u32> {
    let version = probe_u32_property(endpoint, GLOBAL_SHORTCUTS_INTERFACE, "version", timeout)?;
    if version == 0 {
        return Err(AppError::unsupported(
            "desktop portal GlobalShortcuts interface reported version 0",
        ));
    }
    Ok(version)
}

pub(crate) async fn subscribe_global_shortcuts(conn: &Connection) -> AppResult<MessageStream> {
    let rule = MatchRule::builder()
        .msg_type(message::Type::Signal)
        .interface(GLOBAL_SHORTCUTS_INTERFACE)
        .map_err(|err| AppError::internal(format!("invalid GlobalShortcuts interface: {err}")))?
        .build();
    MessageStream::for_match_rule(rule, conn, None)
        .await
        .map_err(|err| {
            AppError::hotkey(format!(
                "could not subscribe to GlobalShortcuts signals: {err}"
            ))
        })
}

pub(crate) async fn subscribe_session_closed(
    conn: &Connection,
    session_handle: &str,
) -> AppResult<MessageStream> {
    let rule = MatchRule::builder()
        .msg_type(message::Type::Signal)
        .interface(PORTAL_SESSION_INTERFACE)
        .map_err(|err| AppError::internal(format!("invalid Session interface: {err}")))?
        .member("Closed")
        .map_err(|err| AppError::internal(format!("invalid Session Closed member: {err}")))?
        .path(session_handle)
        .map_err(|err| AppError::hotkey(format!("invalid portal session handle path: {err}")))?
        .build();
    MessageStream::for_match_rule(rule, conn, None)
        .await
        .map_err(|err| AppError::hotkey(format!("could not subscribe to Session::Closed: {err}")))
}

pub(crate) async fn create_session(
    conn: &Connection,
    destination: &str,
    timeout: Duration,
) -> AppResult<String> {
    let handle_token = next_token("gs_req");
    let session_token = next_token("gs_sess");
    let mut options: HashMap<&str, Value<'_>> = HashMap::new();
    options.insert("handle_token", Value::from(handle_token.as_str()));
    options.insert("session_handle_token", Value::from(session_token.as_str()));

    let body = (options,);
    let (code, results) = call_portal_request(
        conn,
        &handle_token,
        timeout,
        "GlobalShortcuts.CreateSession",
        Some(PermissionKind::PortalGlobalShortcuts),
        ErrorKind::Hotkey,
        || {
            conn.call_method(
                Some(destination),
                PORTAL_OBJECT_PATH,
                Some(GLOBAL_SHORTCUTS_INTERFACE),
                "CreateSession",
                &body,
            )
        },
    )
    .await?;

    match code {
        RESPONSE_SUCCESS => extract_string_or_path(&results, "session_handle").ok_or_else(|| {
            AppError::hotkey("GlobalShortcuts.CreateSession did not return a session_handle")
        }),
        RESPONSE_CANCELLED => Err(AppError::permission_denied(
            Some(PermissionKind::PortalGlobalShortcuts),
            "GlobalShortcuts session authorization was cancelled by the user",
        )),
        other => Err(AppError::hotkey(format!(
            "GlobalShortcuts.CreateSession failed with portal response {other}"
        ))),
    }
}

pub(crate) async fn bind_shortcuts(
    conn: &Connection,
    destination: &str,
    session_handle: &str,
    specs: &[BindSpec],
    timeout: Duration,
) -> AppResult<Option<Vec<PortalShortcutUpdate>>> {
    let session_path = ObjectPath::try_from(session_handle).map_err(|err| {
        AppError::hotkey(format!(
            "invalid portal session handle '{session_handle}': {err}"
        ))
    })?;
    let handle_token = next_token("gs_bind");
    let mut options: HashMap<&str, Value<'_>> = HashMap::new();
    options.insert("handle_token", Value::from(handle_token.as_str()));

    let shortcuts: Vec<(&str, HashMap<&str, Value<'_>>)> = specs
        .iter()
        .map(|spec| {
            let mut props: HashMap<&str, Value<'_>> = HashMap::new();
            props.insert("description", Value::from(spec.description.as_str()));
            props.insert(
                "preferred_trigger",
                Value::from(spec.preferred_trigger.as_str()),
            );
            (spec.id.as_str(), props)
        })
        .collect();

    let body = (session_path, shortcuts, "", options);
    let (code, results) = call_portal_request(
        conn,
        &handle_token,
        timeout,
        "GlobalShortcuts.BindShortcuts",
        Some(PermissionKind::PortalGlobalShortcuts),
        ErrorKind::Hotkey,
        || {
            conn.call_method(
                Some(destination),
                PORTAL_OBJECT_PATH,
                Some(GLOBAL_SHORTCUTS_INTERFACE),
                "BindShortcuts",
                &body,
            )
        },
    )
    .await?;

    match code {
        RESPONSE_SUCCESS => Ok(results
            .get("shortcuts")
            .and_then(|value| parse_shortcuts_value(value))),
        RESPONSE_CANCELLED => Err(AppError::permission_denied(
            Some(PermissionKind::PortalGlobalShortcuts),
            "GlobalShortcuts binding authorization was denied by the user",
        )),
        other => Err(AppError::hotkey(format!(
            "GlobalShortcuts.BindShortcuts failed with portal response {other}"
        ))),
    }
}

pub(crate) fn dispatch_shortcut_signal(shared: &Shared, active_session: &str, msg: &zbus::Message) {
    let header = msg.header();
    let Some(member) = header.member().map(|m| m.as_str()) else {
        return;
    };
    match member {
        "Activated" => {
            if let Ok((session, id, _timestamp, _options)) =
                msg.body()
                    .deserialize::<(OwnedObjectPath, String, u64, HashMap<String, OwnedValue>)>()
                && session.as_str() == active_session
            {
                shared.handle_activated(&id, now_ms());
            }
        }
        "Deactivated" => {
            if let Ok((session, id, _timestamp, _options)) =
                msg.body()
                    .deserialize::<(OwnedObjectPath, String, u64, HashMap<String, OwnedValue>)>()
                && session.as_str() == active_session
            {
                shared.handle_deactivated(&id, now_ms());
            }
        }
        "ShortcutsChanged" => {
            if let Ok((session, entries)) = msg
                .body()
                .deserialize::<(OwnedObjectPath, Vec<(String, HashMap<String, OwnedValue>)>)>()
                && session.as_str() == active_session
            {
                let updates = parse_shortcut_entries(&entries);
                shared.handle_shortcuts_changed(&updates, now_ms());
            }
        }
        _ => {}
    }
}

fn parse_shortcut_entries(
    entries: &[(String, HashMap<String, OwnedValue>)],
) -> Vec<PortalShortcutUpdate> {
    entries
        .iter()
        .map(|(id, info)| match info.get("trigger_description") {
            Some(val) => {
                let mut inner: &Value<'_> = val;
                while let Value::Value(wrapped) = inner {
                    inner = wrapped;
                }
                match inner {
                    Value::Str(text) => PortalShortcutUpdate::bound(id.clone(), text.as_str()),
                    _ => PortalShortcutUpdate::without_description(id.clone()),
                }
            }
            None => PortalShortcutUpdate::without_description(id.clone()),
        })
        .collect()
}

fn parse_shortcuts_value(mut value: &Value<'_>) -> Option<Vec<PortalShortcutUpdate>> {
    while let Value::Value(inner) = value {
        value = inner;
    }
    let Value::Array(items) = value else {
        return None;
    };
    let mut updates = Vec::with_capacity(items.len());
    for item in items.iter() {
        let mut inner = item;
        while let Value::Value(wrapped) = inner {
            inner = wrapped;
        }
        let Value::Structure(structure) = inner else {
            continue;
        };
        let fields = structure.fields();
        let Some(Value::Str(id)) = fields.first() else {
            continue;
        };
        let mut trigger_description = None;
        if let Some(Value::Dict(dict)) = fields.get(1) {
            for (k, v) in dict.iter() {
                if let Value::Str(key) = k
                    && key.as_str() == "trigger_description"
                {
                    let mut desc = v;
                    while let Value::Value(wrapped) = desc {
                        desc = wrapped;
                    }
                    if let Value::Str(text) = desc {
                        let trimmed = text.as_str().trim();
                        trigger_description =
                            Some((!trimmed.is_empty()).then(|| trimmed.to_owned()));
                    }
                }
            }
        }
        updates.push(PortalShortcutUpdate {
            id: id.as_str().to_owned(),
            trigger_description,
        });
    }
    Some(updates)
}
