#![cfg(target_os = "linux")]

//! Mock `org.freedesktop.secrets` D-Bus service hosted on a real session bus.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use futures_lite::future::block_on;
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};
use zbus::{Connection, interface};

use super::mock_secrets_objects::{
    MockPrompt, MockSecretError, MockSession, PromptKind, WireSecret, apply_unlock,
    canonical_paths, extract_string, extract_string_map, register_item, upsert_item,
};

pub const SERVICE_PATH: &str = "/org/freedesktop/secrets";
pub const DEFAULT_ALIAS_PATH: &str = "/org/freedesktop/secrets/aliases/default";
pub const CANONICAL_COLLECTION_PATH: &str = "/org/freedesktop/secrets/collection/login";
pub const NO_PROMPT: &str = "/";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnlockBehavior {
    Immediate,
    PromptApprove,
    PromptCancel,
    PromptApproveWithoutUnlocking,
    RefuseWithoutPrompt,
    PromptTimeout,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActionPromptBehavior {
    None,
    Approve,
    Cancel,
}

#[derive(Debug, Clone)]
pub struct StoredItem {
    pub path: String,
    pub label: String,
    pub attributes: HashMap<String, String>,
    pub secret: Vec<u8>,
    pub content_type: String,
    pub locked: bool,
}

#[derive(Debug)]
pub struct MockSecretsState {
    pub collection_locked: bool,
    pub expose_default_collection: bool,
    pub unlock_behavior: UnlockBehavior,
    pub create_prompt: ActionPromptBehavior,
    pub delete_prompt: ActionPromptBehavior,
    pub next_session_id: u64,
    pub next_item_id: u64,
    pub next_prompt_id: u64,
    pub active_sessions: HashSet<String>,
    pub sessions_opened: usize,
    pub sessions_closed: usize,
    pub unlock_calls: usize,
    pub prompts_triggered: usize,
    pub prompts_dismissed: usize,
    pub items: Vec<StoredItem>,
}

impl Default for MockSecretsState {
    fn default() -> Self {
        Self {
            collection_locked: false,
            expose_default_collection: true,
            unlock_behavior: UnlockBehavior::Immediate,
            create_prompt: ActionPromptBehavior::None,
            delete_prompt: ActionPromptBehavior::None,
            next_session_id: 1,
            next_item_id: 1,
            next_prompt_id: 1,
            active_sessions: HashSet::new(),
            sessions_opened: 0,
            sessions_closed: 0,
            unlock_calls: 0,
            prompts_triggered: 0,
            prompts_dismissed: 0,
            items: Vec::new(),
        }
    }
}

pub struct RunningMockSecrets {
    pub conn: Connection,
    pub state: Arc<Mutex<MockSecretsState>>,
}

impl RunningMockSecrets {
    pub fn start(bus_address: &str, destination: &str, initial: MockSecretsState) -> Self {
        let state = Arc::new(Mutex::new(initial));
        let conn = block_on(async {
            let conn = zbus::connection::Builder::address(bus_address)
                .unwrap()
                .build()
                .await
                .unwrap();

            let service = MockService {
                conn: conn.clone(),
                state: Arc::clone(&state),
            };
            conn.object_server()
                .at(SERVICE_PATH, service)
                .await
                .unwrap();

            let expose = state.lock().unwrap().expose_default_collection;
            if expose {
                let collection = MockCollection {
                    conn: conn.clone(),
                    state: Arc::clone(&state),
                };
                conn.object_server()
                    .at(DEFAULT_ALIAS_PATH, collection)
                    .await
                    .unwrap();
            }

            conn.request_name(destination).await.unwrap();
            conn
        });

        Self { conn, state }
    }

    pub fn set_collection_locked(&self, locked: bool) {
        self.state.lock().unwrap().collection_locked = locked;
    }

    pub fn set_all_items_locked(&self, locked: bool) {
        for item in &mut self.state.lock().unwrap().items {
            item.locked = locked;
        }
    }

    pub fn set_unlock_behavior(&self, behavior: UnlockBehavior) {
        self.state.lock().unwrap().unlock_behavior = behavior;
    }

    pub fn set_create_prompt(&self, behavior: ActionPromptBehavior) {
        self.state.lock().unwrap().create_prompt = behavior;
    }

    pub fn set_delete_prompt(&self, behavior: ActionPromptBehavior) {
        self.state.lock().unwrap().delete_prompt = behavior;
    }
}

struct MockService {
    conn: Connection,
    state: Arc<Mutex<MockSecretsState>>,
}

#[interface(name = "org.freedesktop.Secret.Service")]
impl MockService {
    async fn open_session(
        &self,
        algorithm: &str,
        _input: Value<'_>,
    ) -> Result<(OwnedValue, OwnedObjectPath), MockSecretError> {
        if algorithm != "plain" {
            return Err(MockSecretError::NotSupported(format!(
                "unsupported session algorithm {algorithm}"
            )));
        }
        let path_str = {
            let mut st = self.state.lock().unwrap();
            let id = st.next_session_id;
            st.next_session_id += 1;
            let path = format!("/org/freedesktop/secrets/session/s{id}");
            st.active_sessions.insert(path.clone());
            st.sessions_opened += 1;
            path
        };
        let session = MockSession {
            path: path_str.clone(),
            state: Arc::clone(&self.state),
        };
        self.conn
            .object_server()
            .at(path_str.as_str(), session)
            .await
            .map_err(|err| MockSecretError::Failed(err.to_string()))?;
        let obj = OwnedObjectPath::try_from(path_str).unwrap();
        let output = OwnedValue::try_from(Value::from("")).unwrap();
        Ok((output, obj))
    }

    async fn unlock(
        &self,
        objects: Vec<OwnedObjectPath>,
    ) -> Result<(Vec<OwnedObjectPath>, OwnedObjectPath), MockSecretError> {
        let (behavior, prompt_path) = {
            let mut st = self.state.lock().unwrap();
            st.unlock_calls += 1;
            let behavior = st.unlock_behavior;
            match behavior {
                UnlockBehavior::Immediate => {
                    apply_unlock(&mut st, &objects);
                    let canonical = canonical_paths(&objects);
                    return Ok((canonical, OwnedObjectPath::try_from(NO_PROMPT).unwrap()));
                }
                UnlockBehavior::RefuseWithoutPrompt => {
                    return Ok((Vec::new(), OwnedObjectPath::try_from(NO_PROMPT).unwrap()));
                }
                UnlockBehavior::PromptApprove
                | UnlockBehavior::PromptCancel
                | UnlockBehavior::PromptApproveWithoutUnlocking
                | UnlockBehavior::PromptTimeout => {
                    let id = st.next_prompt_id;
                    st.next_prompt_id += 1;
                    (behavior, format!("/org/freedesktop/secrets/prompt/p{id}"))
                }
            }
        };

        let prompt = MockPrompt {
            conn: self.conn.clone(),
            path: prompt_path.clone(),
            state: Arc::clone(&self.state),
            kind: PromptKind::Unlock { objects, behavior },
        };
        self.conn
            .object_server()
            .at(prompt_path.as_str(), prompt)
            .await
            .map_err(|err| MockSecretError::Failed(err.to_string()))?;
        Ok((Vec::new(), OwnedObjectPath::try_from(prompt_path).unwrap()))
    }
}

struct MockCollection {
    conn: Connection,
    state: Arc<Mutex<MockSecretsState>>,
}

#[interface(name = "org.freedesktop.Secret.Collection")]
impl MockCollection {
    #[zbus(property)]
    fn locked(&self) -> bool {
        self.state.lock().unwrap().collection_locked
    }

    fn search_items(
        &self,
        attributes: HashMap<String, String>,
    ) -> Result<Vec<OwnedObjectPath>, MockSecretError> {
        let st = self.state.lock().unwrap();
        if st.collection_locked {
            return Err(MockSecretError::IsLocked("collection is locked".to_owned()));
        }
        let matches = st
            .items
            .iter()
            .filter(|item| {
                attributes
                    .iter()
                    .all(|(k, v)| item.attributes.get(k) == Some(v))
            })
            .map(|item| OwnedObjectPath::try_from(item.path.clone()).unwrap())
            .collect();
        Ok(matches)
    }

    async fn create_item(
        &self,
        properties: HashMap<String, OwnedValue>,
        secret: WireSecret,
        replace: bool,
    ) -> Result<(OwnedObjectPath, OwnedObjectPath), MockSecretError> {
        let label =
            extract_string(&properties, "org.freedesktop.Secret.Item.Label").unwrap_or_default();
        let attributes = extract_string_map(&properties, "org.freedesktop.Secret.Item.Attributes")
            .ok_or_else(|| MockSecretError::Failed("missing or malformed Attributes".to_owned()))?;

        enum CreateStep {
            Created(String),
            Prompt {
                prompt_path: String,
                approve: bool,
                label: String,
                attributes: HashMap<String, String>,
                value: Vec<u8>,
                content_type: String,
                replace: bool,
            },
        }

        let step = {
            let mut st = self.state.lock().unwrap();
            if st.collection_locked {
                return Err(MockSecretError::IsLocked("collection is locked".to_owned()));
            }
            if !st.active_sessions.contains(secret.session.as_str()) {
                return Err(MockSecretError::NoSession("unknown session".to_owned()));
            }
            match st.create_prompt {
                ActionPromptBehavior::None => {
                    let path = upsert_item(
                        &mut st,
                        label,
                        attributes,
                        secret.value,
                        secret.content_type,
                        replace,
                    );
                    CreateStep::Created(path)
                }
                behavior => {
                    let id = st.next_prompt_id;
                    st.next_prompt_id += 1;
                    CreateStep::Prompt {
                        prompt_path: format!("/org/freedesktop/secrets/prompt/p{id}"),
                        approve: behavior == ActionPromptBehavior::Approve,
                        label,
                        attributes,
                        value: secret.value,
                        content_type: secret.content_type,
                        replace,
                    }
                }
            }
        };

        match step {
            CreateStep::Created(path) => {
                register_item(&self.conn, &self.state, &path).await;
                Ok((
                    OwnedObjectPath::try_from(path).unwrap(),
                    OwnedObjectPath::try_from(NO_PROMPT).unwrap(),
                ))
            }
            CreateStep::Prompt {
                prompt_path,
                approve,
                label,
                attributes,
                value,
                content_type,
                replace,
            } => {
                let prompt = MockPrompt {
                    conn: self.conn.clone(),
                    path: prompt_path.clone(),
                    state: Arc::clone(&self.state),
                    kind: PromptKind::Create {
                        label,
                        attributes,
                        value,
                        content_type,
                        replace,
                        approve,
                    },
                };
                self.conn
                    .object_server()
                    .at(prompt_path.as_str(), prompt)
                    .await
                    .map_err(|err| MockSecretError::Failed(err.to_string()))?;
                Ok((
                    OwnedObjectPath::try_from(NO_PROMPT).unwrap(),
                    OwnedObjectPath::try_from(prompt_path).unwrap(),
                ))
            }
        }
    }
}
