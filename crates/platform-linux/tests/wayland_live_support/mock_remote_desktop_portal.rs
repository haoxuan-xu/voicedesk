#![cfg(target_os = "linux")]

//! Mock `org.freedesktop.portal.RemoteDesktop` service running on a real D-Bus session bus.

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
    MockSession, PORTAL_PATH, SESSION_IFACE, emit_response, opt_string, opt_u32, sender_segment,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordedSelectDevices {
    pub types: Option<u32>,
    pub persist_mode: Option<u32>,
    pub restore_token: Option<String>,
}

pub type KeysymHook = Arc<dyn Fn(i32, u32) + Send + Sync>;

pub struct RemoteDesktopState {
    pub version: u32,
    pub available_device_types: u32,
    pub start_response_code: u32,
    pub granted_devices: Option<u32>,
    pub next_restore_tokens: Vec<String>,
    pub sessions_created: Vec<String>,
    pub sessions_closed: Arc<Mutex<Vec<String>>>,
    pub select_calls: Vec<RecordedSelectDevices>,
    pub keysyms: Vec<(i32, u32)>,
    pub on_keysym: Option<KeysymHook>,
}

impl Default for RemoteDesktopState {
    fn default() -> Self {
        Self {
            version: 2,
            available_device_types: 1,
            start_response_code: 0,
            granted_devices: Some(1),
            next_restore_tokens: Vec::new(),
            sessions_created: Vec::new(),
            sessions_closed: Arc::new(Mutex::new(Vec::new())),
            select_calls: Vec::new(),
            keysyms: Vec::new(),
            on_keysym: None,
        }
    }
}

struct MockRemoteDesktop {
    state: Arc<Mutex<RemoteDesktopState>>,
}

#[interface(name = "org.freedesktop.portal.RemoteDesktop")]
impl MockRemoteDesktop {
    #[zbus(property, name = "version")]
    fn version(&self) -> u32 {
        self.state.lock().unwrap().version
    }

    #[zbus(property)]
    fn available_device_types(&self) -> u32 {
        self.state.lock().unwrap().available_device_types
    }

    async fn create_session(
        &self,
        options: HashMap<String, OwnedValue>,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] conn: &Connection,
        #[zbus(object_server)] server: &ObjectServer,
    ) -> zbus::fdo::Result<OwnedObjectPath> {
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

    async fn select_devices(
        &self,
        _session_handle: ObjectPath<'_>,
        options: HashMap<String, OwnedValue>,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] conn: &Connection,
    ) -> zbus::fdo::Result<OwnedObjectPath> {
        let sender = sender_segment(&header);
        let req_tok = opt_string(&options, "handle_token").unwrap_or_else(|| "sel".to_owned());
        let req_path = format!("/org/freedesktop/portal/desktop/request/{sender}/{req_tok}");

        self.state
            .lock()
            .unwrap()
            .select_calls
            .push(RecordedSelectDevices {
                types: opt_u32(&options, "types"),
                persist_mode: opt_u32(&options, "persist_mode"),
                restore_token: opt_string(&options, "restore_token"),
            });

        let dest = header.sender().map(|s| s.as_str().to_owned());
        emit_response(conn, dest, &req_path, 0, HashMap::new()).await;
        Ok(OwnedObjectPath::try_from(req_path).unwrap())
    }

    async fn start(
        &self,
        _session_handle: ObjectPath<'_>,
        _parent_window: String,
        options: HashMap<String, OwnedValue>,
        #[zbus(header)] header: Header<'_>,
        #[zbus(connection)] conn: &Connection,
    ) -> zbus::fdo::Result<OwnedObjectPath> {
        let sender = sender_segment(&header);
        let req_tok = opt_string(&options, "handle_token").unwrap_or_else(|| "start".to_owned());
        let req_path = format!("/org/freedesktop/portal/desktop/request/{sender}/{req_tok}");

        let (code, devices, token) = {
            let mut st = self.state.lock().unwrap();
            let token = if st.next_restore_tokens.is_empty() {
                None
            } else {
                Some(st.next_restore_tokens.remove(0))
            };
            (st.start_response_code, st.granted_devices, token)
        };

        let mut results: HashMap<String, OwnedValue> = HashMap::new();
        if code == 0 {
            if let Some(devices) = devices {
                results.insert(
                    "devices".to_owned(),
                    OwnedValue::try_from(Value::from(devices)).unwrap(),
                );
            }
            if let Some(token) = token {
                results.insert(
                    "restore_token".to_owned(),
                    OwnedValue::try_from(Value::from(token)).unwrap(),
                );
            }
        }
        let dest = header.sender().map(|s| s.as_str().to_owned());
        emit_response(conn, dest, &req_path, code, results).await;
        Ok(OwnedObjectPath::try_from(req_path).unwrap())
    }

    fn notify_keyboard_keysym(
        &self,
        _session_handle: ObjectPath<'_>,
        _options: HashMap<String, OwnedValue>,
        keysym: i32,
        state: u32,
    ) {
        let hook = {
            let mut st = self.state.lock().unwrap();
            st.keysyms.push((keysym, state));
            st.on_keysym.clone()
        };
        if let Some(hook) = hook {
            hook(keysym, state);
        }
    }
}

pub struct RunningRemoteDesktopPortal {
    pub state: Arc<Mutex<RemoteDesktopState>>,
    conn: Connection,
    stop_tx: std::sync::mpsc::SyncSender<()>,
    thread: Option<JoinHandle<()>>,
}

impl RunningRemoteDesktopPortal {
    pub fn start(bus_address: &str, destination: &str, state: RemoteDesktopState) -> Self {
        let state = Arc::new(Mutex::new(state));
        let iface = MockRemoteDesktop {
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
            .expect("mock remote desktop portal failed to start");
        Self {
            state,
            conn,
            stop_tx,
            thread: Some(thread),
        }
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

impl Drop for RunningRemoteDesktopPortal {
    fn drop(&mut self) {
        let _ = self.stop_tx.send(());
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}
