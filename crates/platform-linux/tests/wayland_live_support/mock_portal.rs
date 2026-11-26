#![cfg(target_os = "linux")]

//! Shared D-Bus helpers for mock desktop portal services on a real session bus.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use zbus::message::Header;
use zbus::zvariant::{OwnedValue, Value};
use zbus::{Connection, interface};

pub const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
pub const REQUEST_IFACE: &str = "org.freedesktop.portal.Request";
pub const SESSION_IFACE: &str = "org.freedesktop.portal.Session";
pub const SHORTCUTS_IFACE: &str = "org.freedesktop.portal.GlobalShortcuts";

pub fn sender_segment(header: &Header<'_>) -> String {
    header
        .sender()
        .map(|s| s.as_str().trim_start_matches(':').replace('.', "_"))
        .unwrap_or_else(|| "unknown".to_owned())
}

pub fn opt_string(options: &HashMap<String, OwnedValue>, key: &str) -> Option<String> {
    let mut val: &Value<'_> = options.get(key)?;
    while let Value::Value(inner) = val {
        val = inner;
    }
    match val {
        Value::Str(s) => Some(s.as_str().to_owned()),
        Value::ObjectPath(p) => Some(p.as_str().to_owned()),
        _ => None,
    }
}

pub fn opt_u32(options: &HashMap<String, OwnedValue>, key: &str) -> Option<u32> {
    let mut val: &Value<'_> = options.get(key)?;
    while let Value::Value(inner) = val {
        val = inner;
    }
    match val {
        Value::U32(n) => Some(*n),
        _ => None,
    }
}

pub async fn emit_response(
    conn: &Connection,
    sender: Option<String>,
    request_path: &str,
    response: u32,
    results: HashMap<String, OwnedValue>,
) {
    let dest = sender.as_deref();
    let _ = conn
        .emit_signal(
            dest,
            request_path,
            REQUEST_IFACE,
            "Response",
            &(response, results),
        )
        .await;
}

pub struct MockSession {
    pub path: String,
    pub closed_log: Arc<Mutex<Vec<String>>>,
}

#[interface(name = "org.freedesktop.portal.Session")]
impl MockSession {
    fn close(&self) {
        self.closed_log.lock().unwrap().push(self.path.clone());
    }
}
