#![cfg(target_os = "linux")]

//! Mock `org.freedesktop.portal.GlobalShortcuts` service running on a real D-Bus session bus.

use std::collections::HashMap;
use std::sync::mpsc::sync_channel;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use futures_lite::future::block_on;
use zbus::connection::Builder;
use zbus::message::Header;
use zbus::object_server::ObjectServer;
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};
use zbus::{Connection, interface};

use super::mock_portal::{
    MockSession, PORTAL_PATH, SESSION_IFACE, SHORTCUTS_IFACE, emit_response, opt_string,
    sender_segment,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedShortcutBind {
    pub id: String,
    pub description: Option<String>,
    pub preferred_trigger: Option<String>,
}

#[derive(Default)]
pub struct ShortcutsState {
    pub version: u32,
    pub bind_response_code: u32,
    pub create_session_error: Option<zbus::fdo::Error>,
    pub bind_shortcuts_error: Option<zbus::fdo::Error>,
    pub bind_descriptions: HashMap<String, String>,
    pub sessions_created: Vec<String>,
    pub sessions_closed: Arc<Mutex<Vec<String>>>,
    pub bind_calls: Vec<Vec<RecordedShortcutBind>>,
}

struct MockGlobalShortcuts {
    state: Arc<Mutex<ShortcutsState>>,
}

#[interface(name = "org.freedesktop.portal.GlobalShortcuts")]
impl MockGlobalShortcuts {
    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        self.state.lock().unwrap().version
    }

    async fn create_session(
        &self,
        options: HashMap<String, OwnedValue>,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] conn: &Connection,
        #[zbus(object_server)] server: &ObjectServer,
    ) -> zbus::fdo::Result<OwnedObjectPath> {
        if let Some(err) = self.state.lock().unwrap().create_session_error.clone() {
            return Err(err);
        }
        let sender = sender_segment(&header);
        let req_tok = opt_string(&options, "handle_token").unwrap_or_else(|| "req".to_owned());
        let sess_tok =
            opt_string(&options, "session_handle_token").unwrap_or_else(|| "sess".to_owned());
        let req_path = format!("/org/freedesktop/portal/desktop/request/{sender}/{req_tok}");
        let sess_path = format!("/org/freedesktop/portal/desktop/session/{sender}/{sess_tok}");

        let closed_log = {
            let mut st = self.state.lock().unwrap();
            st.sessions_created.push(sess_path.clone());
            Arc::clone(&st.sessions_closed)
        };
        let _ = server
            .at(
                sess_path.as_str(),
                MockSession {
                    path: sess_path.clone(),
                    closed_log,
                },
            )
            .await;

        let mut results: HashMap<String, OwnedValue> = HashMap::new();
        results.insert(
            "session_handle".to_owned(),
            OwnedValue::try_from(Value::from(sess_path)).unwrap(),
        );
        let dest = header.sender().map(|s| s.as_str().to_owned());
        emit_response(conn, dest, &req_path, 0, results).await;

        Ok(OwnedObjectPath::try_from(req_path).unwrap())
    }

    async fn bind_shortcuts(
        &self,
        _session_handle: ObjectPath<'_>,
        shortcuts: Vec<(String, HashMap<String, OwnedValue>)>,
        _parent_window: String,
        options: HashMap<String, OwnedValue>,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] conn: &Connection,
    ) -> zbus::fdo::Result<OwnedObjectPath> {
        if let Some(err) = self.state.lock().unwrap().bind_shortcuts_error.clone() {
            return Err(err);
        }
        let sender = sender_segment(&header);
        let req_tok = opt_string(&options, "handle_token").unwrap_or_else(|| "bind".to_owned());
        let req_path = format!("/org/freedesktop/portal/desktop/request/{sender}/{req_tok}");

        let recorded: Vec<RecordedShortcutBind> = shortcuts
            .iter()
            .map(|(id, props)| RecordedShortcutBind {
                id: id.clone(),
                description: opt_string(props, "description"),
                preferred_trigger: opt_string(props, "preferred_trigger"),
            })
            .collect();

        let (code, bound_list) = {
            let mut st = self.state.lock().unwrap();
            st.bind_calls.push(recorded.clone());
            let list: Vec<(String, HashMap<String, OwnedValue>)> = recorded
                .iter()
                .map(|item| {
                    let mut info: HashMap<String, OwnedValue> = HashMap::new();
                    let desc = st
                        .bind_descriptions
                        .get(&item.id)
                        .cloned()
                        .or_else(|| item.preferred_trigger.clone())
                        .unwrap_or_default();
                    info.insert(
                        "trigger_description".to_owned(),
                        OwnedValue::try_from(Value::from(desc)).unwrap(),
                    );
                    (item.id.clone(), info)
                })
                .collect();
            (st.bind_response_code, list)
        };

        let mut results: HashMap<String, OwnedValue> = HashMap::new();
        if code == 0 {
            results.insert(
                "shortcuts".to_owned(),
                OwnedValue::try_from(Value::from(bound_list)).unwrap(),
            );
        }
        let dest = header.sender().map(|s| s.as_str().to_owned());
        emit_response(conn, dest, &req_path, code, results).await;

        Ok(OwnedObjectPath::try_from(req_path).unwrap())
    }
}

pub struct RunningShortcutsPortal {
    pub state: Arc<Mutex<ShortcutsState>>,
    conn: Connection,
    stop_tx: std::sync::mpsc::SyncSender<()>,
    thread: Option<JoinHandle<()>>,
}

impl RunningShortcutsPortal {
    pub fn start(bus_address: &str, destination: &str, state: ShortcutsState) -> Self {
        let state = Arc::new(Mutex::new(state));
        let iface = MockGlobalShortcuts {
            state: Arc::clone(&state),
        };
        let addr = bus_address.to_owned();
        let dest = destination.to_owned();
        let (ready_tx, ready_rx) = sync_channel::<Connection>(1);
        let (stop_tx, stop_rx) = sync_channel::<()>(1);

        let thread = thread::spawn(move || {
            let conn = block_on(async {
                Builder::address(addr.as_str())
                    .unwrap()
                    .name(dest.as_str())
                    .unwrap()
                    .serve_at(PORTAL_PATH, iface)
                    .unwrap()
                    .build()
                    .await
                    .unwrap()
            });
            let _ = ready_tx.send(conn.clone());
            let _ = stop_rx.recv();
            let _ = block_on(conn.close());
        });

        let conn = ready_rx
            .recv()
            .expect("mock shortcuts portal failed to start");
        Self {
            state,
            conn,
            stop_tx,
            thread: Some(thread),
        }
    }

    pub fn emit_activated(&self, session_handle: &str, shortcut_id: &str, ts: u64) {
        let session = ObjectPath::try_from(session_handle).unwrap();
        let opts: HashMap<&str, Value<'_>> = HashMap::new();
        block_on(self.conn.emit_signal(
            None::<&str>,
            PORTAL_PATH,
            SHORTCUTS_IFACE,
            "Activated",
            &(session, shortcut_id, ts, opts),
        ))
        .unwrap();
    }

    pub fn emit_deactivated(&self, session_handle: &str, shortcut_id: &str, ts: u64) {
        let session = ObjectPath::try_from(session_handle).unwrap();
        let opts: HashMap<&str, Value<'_>> = HashMap::new();
        block_on(self.conn.emit_signal(
            None::<&str>,
            PORTAL_PATH,
            SHORTCUTS_IFACE,
            "Deactivated",
            &(session, shortcut_id, ts, opts),
        ))
        .unwrap();
    }

    pub fn emit_shortcuts_changed(&self, session_handle: &str, shortcuts: &[(&str, &str)]) {
        let session = ObjectPath::try_from(session_handle).unwrap();
        let list: Vec<(String, HashMap<String, OwnedValue>)> = shortcuts
            .iter()
            .map(|(id, desc)| {
                let mut info = HashMap::new();
                info.insert(
                    "trigger_description".to_owned(),
                    OwnedValue::try_from(Value::from(*desc)).unwrap(),
                );
                ((*id).to_owned(), info)
            })
            .collect();
        block_on(self.conn.emit_signal(
            None::<&str>,
            PORTAL_PATH,
            SHORTCUTS_IFACE,
            "ShortcutsChanged",
            &(session, list),
        ))
        .unwrap();
    }

    pub fn emit_session_closed(&self, session_handle: &str) {
        let details: HashMap<&str, Value<'_>> = HashMap::new();
        block_on(self.conn.emit_signal(
            None::<&str>,
            session_handle,
            SESSION_IFACE,
            "Closed",
            &(details,),
        ))
        .unwrap();
    }
}

impl Drop for RunningShortcutsPortal {
    fn drop(&mut self) {
        let _ = self.stop_tx.send(());
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}
