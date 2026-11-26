//! Credentials stored in the Linux Secret Service (`org.freedesktop.secrets`) default collection,
//! scoped by a caller-supplied service name.
//!
//! Entries are stored in `/org/freedesktop/secrets/aliases/default` with two flat string
//! attributes, `service` and `key`, so distinct `(service, key)` pairs stay isolated without
//! string escaping. Sessions use the specification-mandatory `plain` algorithm over the local
//! user-isolated D-Bus session bus.

use std::collections::BTreeMap;

use dictation_api::SecretStore;
use dictation_types::{AppError, AppResult, SecretString};

use crate::config::{PlatformConfig, SecretServiceTuning};

#[cfg(target_os = "linux")]
use crate::secrets_dbus::DbusSecretBackend;

/// Well-known D-Bus name for the Secret Service daemon.
pub const SECRET_SERVICE_DESTINATION: &str = "org.freedesktop.secrets";

/// Object path of the root `org.freedesktop.Secret.Service` object.
pub const SECRET_SERVICE_PATH: &str = "/org/freedesktop/secrets";

/// Object path of the default collection alias.
pub const DEFAULT_COLLECTION_PATH: &str = "/org/freedesktop/secrets/aliases/default";

/// Sentinel object path returned by Secret Service methods when no prompt is required.
pub const NO_PROMPT_PATH: &str = "/";

/// Item attribute key holding the caller-supplied service identifier.
pub const ATTR_SERVICE: &str = "service";

/// Item attribute key holding the caller-supplied secret key name.
pub const ATTR_KEY: &str = "key";

/// MIME content type attached to UTF-8 text secrets stored in Secret Service.
pub const SECRET_CONTENT_TYPE: &str = "text/plain";

/// Session transfer algorithm passed to `Service.OpenSession`.
pub const PLAIN_SESSION_ALGORITHM: &str = "plain";

pub fn validate_service(service: &str) -> AppResult<()> {
    if service.trim().is_empty() {
        return Err(AppError::validation(
            "secret service name must not be empty",
        ));
    }
    if service.contains('\0') {
        return Err(AppError::validation(
            "secret service name must not contain NUL characters",
        ));
    }
    Ok(())
}

pub fn validate_key(key: &str) -> AppResult<()> {
    if key.trim().is_empty() {
        return Err(AppError::validation("secret key must not be empty"));
    }
    if key.contains('\0') {
        return Err(AppError::validation(
            "secret key must not contain NUL characters",
        ));
    }
    Ok(())
}

/// Builds the Secret Service item lookup/creation attributes for `(service, key)`.
pub fn item_attributes(service: &str, key: &str) -> AppResult<BTreeMap<String, String>> {
    validate_service(service)?;
    validate_key(key)?;
    let mut attributes = BTreeMap::new();
    attributes.insert(ATTR_SERVICE.to_owned(), service.to_owned());
    attributes.insert(ATTR_KEY.to_owned(), key.to_owned());
    Ok(attributes)
}

/// Builds the Secret Service item label (`<service>: <key>`) for `(service, key)`.
pub fn item_label(service: &str, key: &str) -> AppResult<String> {
    validate_service(service)?;
    validate_key(key)?;
    Ok(format!("{service}: {key}"))
}

/// Returns `true` when a Secret Service method returned a real `Prompt` object path rather than
/// the no-prompt sentinel `/`.
pub fn is_prompt_required(prompt_path: &str) -> bool {
    !prompt_path.is_empty() && prompt_path != NO_PROMPT_PATH
}

/// Decodes raw secret bytes read from Secret Service into a UTF-8 [`SecretString`].
pub fn decode_secret_bytes(bytes: Vec<u8>) -> AppResult<SecretString> {
    let text = String::from_utf8(bytes)
        .map_err(|_| AppError::secret("Secret Service entry is not valid UTF-8"))?;
    Ok(SecretString::new(text))
}

/// Low-level Secret Service operations behind [`SecretServiceStore`], abstracted so validation,
/// attribute formatting and UTF-8 error rules stay testable off Linux.
pub trait SecretBackend: Send + Sync {
    fn read(&self, attributes: &BTreeMap<String, String>) -> AppResult<Option<Vec<u8>>>;
    fn write(
        &self,
        label: &str,
        attributes: &BTreeMap<String, String>,
        value: &[u8],
    ) -> AppResult<()>;
    fn delete(&self, attributes: &BTreeMap<String, String>) -> AppResult<bool>;
}

/// [`SecretStore`] parameterized by a [`SecretBackend`] under one service name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretServiceStore<B> {
    service: String,
    backend: B,
}

impl<B> SecretServiceStore<B> {
    pub fn with_backend(service: impl Into<String>, backend: B) -> AppResult<Self> {
        let service = service.into();
        validate_service(&service)?;
        Ok(Self { service, backend })
    }

    pub fn service(&self) -> &str {
        &self.service
    }
}

impl<B: SecretBackend> SecretStore for SecretServiceStore<B> {
    fn get_secret(&self, key: &str) -> AppResult<Option<SecretString>> {
        let attributes = item_attributes(&self.service, key)?;
        let Some(bytes) = self.backend.read(&attributes)? else {
            return Ok(None);
        };
        Ok(Some(decode_secret_bytes(bytes)?))
    }

    fn set_secret(&self, key: &str, secret: SecretString) -> AppResult<()> {
        let attributes = item_attributes(&self.service, key)?;
        let label = item_label(&self.service, key)?;
        self.backend
            .write(&label, &attributes, secret.expose_secret().as_bytes())
    }

    fn delete_secret(&self, key: &str) -> AppResult<bool> {
        let attributes = item_attributes(&self.service, key)?;
        self.backend.delete(&attributes)
    }
}

/// [`SecretStore`] backed by the Linux D-Bus Secret Service (`org.freedesktop.secrets`).
#[derive(Debug, Clone)]
pub struct LinuxSecretStore {
    #[cfg(target_os = "linux")]
    inner: SecretServiceStore<DbusSecretBackend>,
    #[cfg(not(target_os = "linux"))]
    service: String,
}

impl LinuxSecretStore {
    /// Creates a store scoped to `service` using the bundled package configuration.
    ///
    /// Fails with [`dictation_types::ErrorKind::Validation`] when `service` is empty or contains
    /// NUL characters, and with [`dictation_types::ErrorKind::Unsupported`] off Linux. Missing
    /// Secret Service daemons are reported as [`dictation_types::ErrorKind::SecretStore`] when
    /// operations are called, without falling back to plaintext files.
    pub fn new(service: impl Into<String>) -> AppResult<Self> {
        let config = PlatformConfig::bundled()?;
        Self::with_tuning(service, config.secrets)
    }

    pub fn with_tuning(service: impl Into<String>, tuning: SecretServiceTuning) -> AppResult<Self> {
        let service = service.into();
        validate_service(&service)?;
        tuning.validate()?;
        #[cfg(target_os = "linux")]
        {
            let backend = DbusSecretBackend::default_service(tuning);
            let inner = SecretServiceStore::with_backend(service, backend)?;
            Ok(Self { inner })
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = service;
            Err(AppError::unsupported(
                "Linux Secret Service is only supported on Linux",
            ))
        }
    }

    /// Connects explicitly to a named Secret Service destination (optionally on a private bus
    /// address), for integration tests.
    #[cfg(target_os = "linux")]
    pub fn for_service(
        service: impl Into<String>,
        bus_address: Option<String>,
        destination: impl Into<String>,
        tuning: SecretServiceTuning,
    ) -> AppResult<Self> {
        let service = service.into();
        validate_service(&service)?;
        tuning.validate()?;
        let destination = destination.into();
        if destination.trim().is_empty() || destination.contains('\0') {
            return Err(AppError::validation(
                "Secret Service D-Bus destination must not be empty",
            ));
        }
        if let Some(address) = bus_address.as_deref()
            && (address.trim().is_empty() || address.contains('\0'))
        {
            return Err(AppError::validation(
                "Secret Service D-Bus address must not be empty",
            ));
        }
        let backend = DbusSecretBackend::custom(bus_address, destination, tuning);
        let inner = SecretServiceStore::with_backend(service, backend)?;
        Ok(Self { inner })
    }

    pub fn service(&self) -> &str {
        #[cfg(target_os = "linux")]
        {
            self.inner.service()
        }
        #[cfg(not(target_os = "linux"))]
        {
            &self.service
        }
    }
}

impl SecretStore for LinuxSecretStore {
    fn get_secret(&self, key: &str) -> AppResult<Option<SecretString>> {
        #[cfg(target_os = "linux")]
        {
            self.inner.get_secret(key)
        }
        #[cfg(not(target_os = "linux"))]
        {
            validate_key(key)?;
            Err(AppError::unsupported(
                "Linux Secret Service is only supported on Linux",
            ))
        }
    }

    fn set_secret(&self, key: &str, secret: SecretString) -> AppResult<()> {
        #[cfg(target_os = "linux")]
        {
            self.inner.set_secret(key, secret)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = secret;
            validate_key(key)?;
            Err(AppError::unsupported(
                "Linux Secret Service is only supported on Linux",
            ))
        }
    }

    fn delete_secret(&self, key: &str) -> AppResult<bool> {
        #[cfg(target_os = "linux")]
        {
            self.inner.delete_secret(key)
        }
        #[cfg(not(target_os = "linux"))]
        {
            validate_key(key)?;
            Err(AppError::unsupported(
                "Linux Secret Service is only supported on Linux",
            ))
        }
    }
}
