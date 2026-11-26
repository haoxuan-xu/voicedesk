//! D-Bus backend for the Linux Secret Service (`org.freedesktop.secrets`) over `zbus`.

use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

use dictation_types::{AppError, AppResult};
use futures_lite::future::block_on;
use serde::{Deserialize, Serialize};
use zbus::Connection;
use zbus::zvariant::{DynamicType, ObjectPath, OwnedObjectPath, OwnedValue, Type, Value};

use crate::config::SecretServiceTuning;
use crate::secrets::{
    DEFAULT_COLLECTION_PATH, NO_PROMPT_PATH, SECRET_CONTENT_TYPE, SECRET_SERVICE_DESTINATION,
    SECRET_SERVICE_PATH, SecretBackend, is_prompt_required,
};
use crate::secrets_wire::{
    call_method_timeout, close_session_best_effort, connect_bus, is_locked_error, map_dbus_error,
    object_path, open_plain_session, run_prompt, unwrap_bool,
};

const DBUS_PROPERTIES_INTERFACE: &str = "org.freedesktop.DBus.Properties";
const SERVICE_INTERFACE: &str = "org.freedesktop.Secret.Service";
const COLLECTION_INTERFACE: &str = "org.freedesktop.Secret.Collection";
const ITEM_INTERFACE: &str = "org.freedesktop.Secret.Item";

const ITEM_PROP_LABEL: &str = "org.freedesktop.Secret.Item.Label";
const ITEM_PROP_ATTRIBUTES: &str = "org.freedesktop.Secret.Item.Attributes";

/// Wire representation of the Secret Service `Secret` structure `(oayays)`.
#[derive(Clone, Type, Serialize, Deserialize)]
struct SecretStruct {
    session: OwnedObjectPath,
    parameters: Vec<u8>,
    value: Vec<u8>,
    content_type: String,
}

#[derive(Debug, Clone)]
pub(crate) struct DbusSecretBackend {
    bus_address: Option<String>,
    destination: String,
    dbus_timeout: Duration,
    prompt_timeout: Duration,
}

impl DbusSecretBackend {
    pub(crate) fn default_service(tuning: SecretServiceTuning) -> Self {
        Self::custom(None, SECRET_SERVICE_DESTINATION.to_owned(), tuning)
    }

    pub(crate) fn custom(
        bus_address: Option<String>,
        destination: String,
        tuning: SecretServiceTuning,
    ) -> Self {
        Self {
            bus_address,
            destination,
            dbus_timeout: Duration::from_millis(tuning.dbus_timeout_ms),
            prompt_timeout: Duration::from_millis(tuning.prompt_timeout_ms),
        }
    }

    async fn call<B: Serialize + DynamicType>(
        &self,
        conn: &Connection,
        path: ObjectPath<'_>,
        interface: &str,
        method: &str,
        body: &B,
        what: &str,
    ) -> Result<zbus::Message, zbus::Error> {
        call_method_timeout(
            conn,
            &self.destination,
            path,
            interface,
            method,
            body,
            self.dbus_timeout,
            what,
        )
        .await
    }

    fn err(&self, operation: &str, path: &str, err: &zbus::Error) -> AppError {
        map_dbus_error(&self.destination, operation, path, err)
    }

    async fn read_locked(&self, conn: &Connection, path: &str, interface: &str) -> AppResult<bool> {
        let reply = self
            .call(
                conn,
                object_path(path)?,
                DBUS_PROPERTIES_INTERFACE,
                "Get",
                &(interface, "Locked"),
                "reading Secret Service lock state",
            )
            .await
            .map_err(|err| self.err("read lock state", path, &err))?;
        let value: OwnedValue = reply.body().deserialize().map_err(|err| {
            AppError::secret(format!(
                "Secret Service returned malformed Locked property: {err}"
            ))
        })?;
        unwrap_bool(&value).ok_or_else(|| {
            AppError::secret("Secret Service Locked property did not contain a boolean")
        })
    }

    async fn ensure_unlocked(
        &self,
        conn: &Connection,
        path: &str,
        interface: &str,
    ) -> AppResult<()> {
        if !self.read_locked(conn, path, interface).await? {
            return Ok(());
        }
        self.unlock_object(conn, path, interface).await
    }

    async fn unlock_object(&self, conn: &Connection, path: &str, interface: &str) -> AppResult<()> {
        let targets = [object_path(path)?];
        let service_path = ObjectPath::from_static_str_unchecked(SECRET_SERVICE_PATH);
        let reply = self
            .call(
                conn,
                service_path,
                SERVICE_INTERFACE,
                "Unlock",
                &(&targets[..],),
                "unlocking Secret Service object",
            )
            .await
            .map_err(|err| self.err("unlock", path, &err))?;
        let (unlocked, prompt): (Vec<OwnedObjectPath>, OwnedObjectPath) =
            reply.body().deserialize().map_err(|err| {
                AppError::secret(format!(
                    "Secret Service Unlock returned malformed reply: {err}"
                ))
            })?;

        if is_prompt_required(prompt.as_str()) {
            run_prompt(
                conn,
                &self.destination,
                prompt.as_str(),
                "unlock",
                self.dbus_timeout,
                self.prompt_timeout,
            )
            .await?;
        } else if unlocked.is_empty() {
            return Err(AppError::secret(format!(
                "Secret Service did not unlock {path}"
            )));
        }

        if self.read_locked(conn, path, interface).await? {
            return Err(AppError::secret(format!(
                "Secret Service object {path} remained locked after unlock"
            )));
        }
        Ok(())
    }

    async fn search_items(
        &self,
        conn: &Connection,
        attributes: &BTreeMap<String, String>,
    ) -> AppResult<Vec<OwnedObjectPath>> {
        let query: HashMap<&str, &str> = attributes
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        match self.search_items_once(conn, &query).await {
            Ok(items) => Ok(items),
            Err(err) if is_locked_error(&err) => {
                self.unlock_object(conn, DEFAULT_COLLECTION_PATH, COLLECTION_INTERFACE)
                    .await?;
                self.search_items_once(conn, &query)
                    .await
                    .map_err(|retry| self.err("search", DEFAULT_COLLECTION_PATH, &retry))
            }
            Err(err) => Err(self.err("search", DEFAULT_COLLECTION_PATH, &err)),
        }
    }

    async fn search_items_once(
        &self,
        conn: &Connection,
        query: &HashMap<&str, &str>,
    ) -> Result<Vec<OwnedObjectPath>, zbus::Error> {
        let collection = ObjectPath::from_static_str_unchecked(DEFAULT_COLLECTION_PATH);
        let reply = self
            .call(
                conn,
                collection,
                COLLECTION_INTERFACE,
                "SearchItems",
                &(query,),
                "searching Secret Service items",
            )
            .await?;
        reply.body().deserialize()
    }

    async fn read_async(
        &self,
        attributes: &BTreeMap<String, String>,
    ) -> AppResult<Option<Vec<u8>>> {
        let conn = connect_bus(self.bus_address.as_deref(), self.dbus_timeout).await?;
        self.ensure_unlocked(&conn, DEFAULT_COLLECTION_PATH, COLLECTION_INTERFACE)
            .await?;

        let items = self.search_items(&conn, attributes).await?;
        let Some(item_path) = items.first() else {
            return Ok(None);
        };

        self.ensure_unlocked(&conn, item_path.as_str(), ITEM_INTERFACE)
            .await?;

        let session = open_plain_session(&conn, &self.destination, self.dbus_timeout).await?;
        let result = self.get_item_secret(&conn, item_path, &session).await;
        close_session_best_effort(&conn, &self.destination, &session, self.dbus_timeout).await;
        result.map(Some)
    }

    async fn get_item_secret(
        &self,
        conn: &Connection,
        item_path: &OwnedObjectPath,
        session: &OwnedObjectPath,
    ) -> AppResult<Vec<u8>> {
        match self.get_item_secret_once(conn, item_path, session).await {
            Ok(secret) => Ok(secret.value),
            Err(err) if is_locked_error(&err) => {
                self.unlock_object(conn, item_path.as_str(), ITEM_INTERFACE)
                    .await?;
                self.get_item_secret_once(conn, item_path, session)
                    .await
                    .map(|secret| secret.value)
                    .map_err(|retry| self.err("read", item_path.as_str(), &retry))
            }
            Err(err) => Err(self.err("read", item_path.as_str(), &err)),
        }
    }

    async fn get_item_secret_once(
        &self,
        conn: &Connection,
        item_path: &OwnedObjectPath,
        session: &OwnedObjectPath,
    ) -> Result<SecretStruct, zbus::Error> {
        let reply = self
            .call(
                conn,
                item_path.as_ref(),
                ITEM_INTERFACE,
                "GetSecret",
                &(session,),
                "reading Secret Service item",
            )
            .await?;
        reply.body().deserialize()
    }

    async fn write_async(
        &self,
        label: &str,
        attributes: &BTreeMap<String, String>,
        value: &[u8],
    ) -> AppResult<()> {
        let conn = connect_bus(self.bus_address.as_deref(), self.dbus_timeout).await?;
        self.ensure_unlocked(&conn, DEFAULT_COLLECTION_PATH, COLLECTION_INTERFACE)
            .await?;

        let session = open_plain_session(&conn, &self.destination, self.dbus_timeout).await?;
        let result = self
            .create_item(&conn, &session, label, attributes, value)
            .await;
        close_session_best_effort(&conn, &self.destination, &session, self.dbus_timeout).await;
        result
    }

    async fn create_item(
        &self,
        conn: &Connection,
        session: &OwnedObjectPath,
        label: &str,
        attributes: &BTreeMap<String, String>,
        value: &[u8],
    ) -> AppResult<()> {
        let (item, prompt) = match self
            .create_item_once(conn, session, label, attributes, value)
            .await
        {
            Ok(reply) => reply,
            Err(err) if is_locked_error(&err) => {
                self.unlock_object(conn, DEFAULT_COLLECTION_PATH, COLLECTION_INTERFACE)
                    .await?;
                self.create_item_once(conn, session, label, attributes, value)
                    .await
                    .map_err(|retry| self.err("write", DEFAULT_COLLECTION_PATH, &retry))?
            }
            Err(err) => return Err(self.err("write", DEFAULT_COLLECTION_PATH, &err)),
        };

        if is_prompt_required(prompt.as_str()) {
            run_prompt(
                conn,
                &self.destination,
                prompt.as_str(),
                "write",
                self.dbus_timeout,
                self.prompt_timeout,
            )
            .await?;
            return Ok(());
        }
        if item.as_str() == NO_PROMPT_PATH {
            return Err(AppError::secret(
                "Secret Service CreateItem returned neither an item nor a prompt",
            ));
        }
        Ok(())
    }

    async fn create_item_once(
        &self,
        conn: &Connection,
        session: &OwnedObjectPath,
        label: &str,
        attributes: &BTreeMap<String, String>,
        value: &[u8],
    ) -> Result<(OwnedObjectPath, OwnedObjectPath), zbus::Error> {
        let attrs: HashMap<&str, &str> = attributes
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        let mut properties: HashMap<&str, Value<'_>> = HashMap::new();
        properties.insert(ITEM_PROP_LABEL, Value::from(label));
        properties.insert(ITEM_PROP_ATTRIBUTES, Value::from(attrs));
        let secret = SecretStruct {
            session: session.clone(),
            parameters: Vec::new(),
            value: value.to_vec(),
            content_type: SECRET_CONTENT_TYPE.to_owned(),
        };
        let collection = ObjectPath::from_static_str_unchecked(DEFAULT_COLLECTION_PATH);
        let reply = self
            .call(
                conn,
                collection,
                COLLECTION_INTERFACE,
                "CreateItem",
                &(properties, secret, true),
                "writing Secret Service item",
            )
            .await?;
        reply.body().deserialize()
    }

    async fn delete_async(&self, attributes: &BTreeMap<String, String>) -> AppResult<bool> {
        let conn = connect_bus(self.bus_address.as_deref(), self.dbus_timeout).await?;
        self.ensure_unlocked(&conn, DEFAULT_COLLECTION_PATH, COLLECTION_INTERFACE)
            .await?;

        let items = self.search_items(&conn, attributes).await?;
        if items.is_empty() {
            return Ok(false);
        }

        for item_path in &items {
            self.delete_item(&conn, item_path).await?;
        }
        Ok(true)
    }

    async fn delete_item(&self, conn: &Connection, item_path: &OwnedObjectPath) -> AppResult<()> {
        let prompt = match self.delete_item_once(conn, item_path).await {
            Ok(prompt) => prompt,
            Err(err) if is_locked_error(&err) => {
                self.unlock_object(conn, item_path.as_str(), ITEM_INTERFACE)
                    .await?;
                self.delete_item_once(conn, item_path)
                    .await
                    .map_err(|retry| self.err("delete", item_path.as_str(), &retry))?
            }
            Err(err) => return Err(self.err("delete", item_path.as_str(), &err)),
        };

        if is_prompt_required(prompt.as_str()) {
            run_prompt(
                conn,
                &self.destination,
                prompt.as_str(),
                "delete",
                self.dbus_timeout,
                self.prompt_timeout,
            )
            .await?;
        }
        Ok(())
    }

    async fn delete_item_once(
        &self,
        conn: &Connection,
        item_path: &OwnedObjectPath,
    ) -> Result<OwnedObjectPath, zbus::Error> {
        let reply = self
            .call(
                conn,
                item_path.as_ref(),
                ITEM_INTERFACE,
                "Delete",
                &(),
                "deleting Secret Service item",
            )
            .await?;
        reply.body().deserialize()
    }
}

impl SecretBackend for DbusSecretBackend {
    fn read(&self, attributes: &BTreeMap<String, String>) -> AppResult<Option<Vec<u8>>> {
        block_on(self.read_async(attributes))
    }

    fn write(
        &self,
        label: &str,
        attributes: &BTreeMap<String, String>,
        value: &[u8],
    ) -> AppResult<()> {
        block_on(self.write_async(label, attributes, value))
    }

    fn delete(&self, attributes: &BTreeMap<String, String>) -> AppResult<bool> {
        block_on(self.delete_async(attributes))
    }
}
