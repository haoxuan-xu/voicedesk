#![cfg(target_os = "linux")]

//! Item, Prompt, Session and error helpers for the mock `org.freedesktop.secrets` D-Bus service.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Type, Value};
use zbus::{Connection, DBusError, interface};

use super::mock_secrets::{
    ActionPromptBehavior, CANONICAL_COLLECTION_PATH, DEFAULT_ALIAS_PATH, MockSecretsState,
    NO_PROMPT, StoredItem, UnlockBehavior,
};

const PROMPT_IFACE: &str = "org.freedesktop.Secret.Prompt";

#[derive(Debug, DBusError)]
#[zbus(prefix = "org.freedesktop.Secret.Error")]
pub enum MockSecretError {
    #[zbus(error)]
    ZBus(zbus::Error),
    IsLocked(String),
    NoSession(String),
    NoSuchObject(String),
    NotSupported(String),
    Failed(String),
}

#[derive(Debug, Clone, Type, Serialize, Deserialize)]
pub struct WireSecret {
    pub session: OwnedObjectPath,
    pub parameters: Vec<u8>,
    pub value: Vec<u8>,
    pub content_type: String,
}

pub struct MockItem {
    pub conn: Connection,
    pub path: String,
    pub state: Arc<Mutex<MockSecretsState>>,
}

#[interface(name = "org.freedesktop.Secret.Item")]
impl MockItem {
    #[zbus(property)]
    fn locked(&self) -> bool {
        let st = self.state.lock().unwrap();
        st.collection_locked
            || st
                .items
                .iter()
                .find(|i| i.path == self.path)
                .is_some_and(|i| i.locked)
    }

    fn get_secret(&self, session: OwnedObjectPath) -> Result<WireSecret, MockSecretError> {
        let st = self.state.lock().unwrap();
        if !st.active_sessions.contains(session.as_str()) {
            return Err(MockSecretError::NoSession("unknown session".to_owned()));
        }
        if st.collection_locked {
            return Err(MockSecretError::IsLocked("collection is locked".to_owned()));
        }
        let item = st
            .items
            .iter()
            .find(|i| i.path == self.path)
            .ok_or_else(|| MockSecretError::NoSuchObject("item removed".to_owned()))?;
        if item.locked {
            return Err(MockSecretError::IsLocked("item is locked".to_owned()));
        }
        Ok(WireSecret {
            session,
            parameters: Vec::new(),
            value: item.secret.clone(),
            content_type: item.content_type.clone(),
        })
    }

    async fn delete(&self) -> Result<OwnedObjectPath, MockSecretError> {
        let (delete_prompt, prompt_path) = {
            let mut st = self.state.lock().unwrap();
            if st.collection_locked {
                return Err(MockSecretError::IsLocked("collection is locked".to_owned()));
            }
            let item_locked = st
                .items
                .iter()
                .find(|i| i.path == self.path)
                .is_some_and(|i| i.locked);
            if item_locked {
                return Err(MockSecretError::IsLocked("item is locked".to_owned()));
            }
            match st.delete_prompt {
                ActionPromptBehavior::None => {
                    st.items.retain(|i| i.path != self.path);
                    return Ok(OwnedObjectPath::try_from(NO_PROMPT).unwrap());
                }
                behavior => {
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
            kind: PromptKind::Delete {
                item_path: self.path.clone(),
                approve: delete_prompt == ActionPromptBehavior::Approve,
            },
        };
        self.conn
            .object_server()
            .at(prompt_path.as_str(), prompt)
            .await
            .map_err(|err| MockSecretError::Failed(err.to_string()))?;
        Ok(OwnedObjectPath::try_from(prompt_path).unwrap())
    }
}

pub struct MockSession {
    pub path: String,
    pub state: Arc<Mutex<MockSecretsState>>,
}

#[interface(name = "org.freedesktop.Secret.Session")]
impl MockSession {
    fn close(&self) {
        let mut st = self.state.lock().unwrap();
        if st.active_sessions.remove(&self.path) {
            st.sessions_closed += 1;
        }
    }
}

pub enum PromptKind {
    Unlock {
        objects: Vec<OwnedObjectPath>,
        behavior: UnlockBehavior,
    },
    Create {
        label: String,
        attributes: HashMap<String, String>,
        value: Vec<u8>,
        content_type: String,
        replace: bool,
        approve: bool,
    },
    Delete {
        item_path: String,
        approve: bool,
    },
}

pub struct MockPrompt {
    pub conn: Connection,
    pub path: String,
    pub state: Arc<Mutex<MockSecretsState>>,
    pub kind: PromptKind,
}

#[interface(name = "org.freedesktop.Secret.Prompt")]
impl MockPrompt {
    async fn prompt(&self, _window_id: &str) -> Result<(), MockSecretError> {
        self.state.lock().unwrap().prompts_triggered += 1;
        let (dismissed, result): (bool, OwnedValue) = match &self.kind {
            PromptKind::Unlock { objects, behavior } => match behavior {
                UnlockBehavior::PromptTimeout => return Ok(()),
                UnlockBehavior::PromptCancel => {
                    (true, OwnedValue::try_from(Value::from("")).unwrap())
                }
                UnlockBehavior::PromptApprove => {
                    apply_unlock(&mut self.state.lock().unwrap(), objects);
                    let paths = canonical_paths(objects);
                    (false, OwnedValue::try_from(Value::from(paths)).unwrap())
                }
                UnlockBehavior::PromptApproveWithoutUnlocking => {
                    let paths = canonical_paths(objects);
                    (false, OwnedValue::try_from(Value::from(paths)).unwrap())
                }
                UnlockBehavior::Immediate | UnlockBehavior::RefuseWithoutPrompt => {
                    (true, OwnedValue::try_from(Value::from("")).unwrap())
                }
            },
            PromptKind::Create {
                label,
                attributes,
                value,
                content_type,
                replace,
                approve,
            } => {
                if *approve {
                    let path = upsert_item(
                        &mut self.state.lock().unwrap(),
                        label.clone(),
                        attributes.clone(),
                        value.clone(),
                        content_type.clone(),
                        *replace,
                    );
                    register_item(&self.conn, &self.state, &path).await;
                    let obj = ObjectPath::try_from(path).unwrap();
                    (false, OwnedValue::try_from(Value::from(obj)).unwrap())
                } else {
                    (true, OwnedValue::try_from(Value::from("")).unwrap())
                }
            }
            PromptKind::Delete { item_path, approve } => {
                if *approve {
                    self.state
                        .lock()
                        .unwrap()
                        .items
                        .retain(|i| i.path != *item_path);
                    (false, OwnedValue::try_from(Value::from("")).unwrap())
                } else {
                    (true, OwnedValue::try_from(Value::from("")).unwrap())
                }
            }
        };

        let _ = self
            .conn
            .emit_signal(
                Option::<&str>::None,
                self.path.as_str(),
                PROMPT_IFACE,
                "Completed",
                &(dismissed, result),
            )
            .await;
        Ok(())
    }

    fn dismiss(&self) {
        self.state.lock().unwrap().prompts_dismissed += 1;
    }
}

pub fn apply_unlock(st: &mut MockSecretsState, objects: &[OwnedObjectPath]) {
    for obj in objects {
        if obj.as_str() == DEFAULT_ALIAS_PATH || obj.as_str() == CANONICAL_COLLECTION_PATH {
            st.collection_locked = false;
        }
        for item in &mut st.items {
            if item.path == obj.as_str() {
                item.locked = false;
            }
        }
    }
}

pub fn canonical_paths(objects: &[OwnedObjectPath]) -> Vec<OwnedObjectPath> {
    objects
        .iter()
        .map(|obj| {
            if obj.as_str() == DEFAULT_ALIAS_PATH {
                OwnedObjectPath::try_from(CANONICAL_COLLECTION_PATH).unwrap()
            } else {
                obj.clone()
            }
        })
        .collect()
}

pub fn upsert_item(
    st: &mut MockSecretsState,
    label: String,
    attributes: HashMap<String, String>,
    value: Vec<u8>,
    content_type: String,
    replace: bool,
) -> String {
    if replace && let Some(existing) = st.items.iter_mut().find(|i| i.attributes == attributes) {
        existing.label = label;
        existing.secret = value;
        existing.content_type = content_type;
        return existing.path.clone();
    }
    let id = st.next_item_id;
    st.next_item_id += 1;
    let path = format!("{CANONICAL_COLLECTION_PATH}/{id}");
    st.items.push(StoredItem {
        path: path.clone(),
        label,
        attributes,
        secret: value,
        content_type,
        locked: false,
    });
    path
}

pub async fn register_item(conn: &Connection, state: &Arc<Mutex<MockSecretsState>>, path: &str) {
    let item = MockItem {
        conn: conn.clone(),
        path: path.to_owned(),
        state: Arc::clone(state),
    };
    let _ = conn.object_server().at(path, item).await;
}

pub fn extract_string(map: &HashMap<String, OwnedValue>, key: &str) -> Option<String> {
    let mut val: &Value<'_> = map.get(key)?;
    while let Value::Value(inner) = val {
        val = inner;
    }
    match val {
        Value::Str(s) => Some(s.as_str().to_owned()),
        _ => None,
    }
}

pub fn extract_string_map(
    map: &HashMap<String, OwnedValue>,
    key: &str,
) -> Option<HashMap<String, String>> {
    let mut val: &Value<'_> = map.get(key)?;
    while let Value::Value(inner) = val {
        val = inner;
    }
    let Value::Dict(dict) = val else {
        return None;
    };
    let mut out = HashMap::new();
    for (k, v) in dict.iter() {
        let (Value::Str(ks), Value::Str(vs)) = (k, v) else {
            return None;
        };
        out.insert(ks.as_str().to_owned(), vs.as_str().to_owned());
    }
    Some(out)
}
