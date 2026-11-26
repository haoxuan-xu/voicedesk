use crate::{
    AppError, AppResult, Language, ModelDescriptor, ModelId, ModelKind, PlatformTarget, ProviderId,
};

const RESERVED_ENGINE_SETTINGS: &[&str] = &["protocol", "endpoint", "secretKey", "remoteModel"];

/// A selectable regional endpoint under a cloud speech recognition provider.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudAsrRegion {
    pub id: String,
    pub name: String,
    /// Optional BCP 47 language tag to localized region label pairs so adding a provider or
    /// region requires catalog data only.
    pub localized_names: Vec<(String, String)>,
    pub endpoint: String,
    /// Optional secret store account key isolated to this region; when `None`, the parent
    /// provider's `secret_key` is used.
    pub secret_key: Option<String>,
}

impl CloudAsrRegion {
    pub fn validate(&self, provider_id: &ProviderId) -> AppResult<()> {
        validate_identifier(
            &self.id,
            &format!("cloud provider '{provider_id}' region id"),
        )?;
        validate_plain_required(
            &self.name,
            &format!("cloud provider '{provider_id}' region '{}' name", self.id),
        )?;
        validate_ws_url(
            &self.endpoint,
            &format!(
                "cloud provider '{provider_id}' region '{}' endpoint",
                self.id
            ),
        )?;
        if let Some(secret_key) = &self.secret_key {
            validate_secret_key(
                secret_key,
                &format!(
                    "cloud provider '{provider_id}' region '{}' secretKey",
                    self.id
                ),
            )?;
        }
        for (position, (tag, label)) in self.localized_names.iter().enumerate() {
            Language::parse(tag).map_err(|err| {
                AppError::validation(format!(
                    "cloud provider '{provider_id}' region '{}' localized name tag '{tag}' is not valid: {}",
                    self.id, err.message
                ))
            })?;
            validate_plain_required(
                label,
                &format!(
                    "cloud provider '{provider_id}' region '{}' localized name for '{tag}'",
                    self.id
                ),
            )?;
            if self.localized_names[..position]
                .iter()
                .any(|(other, _)| other.eq_ignore_ascii_case(tag))
            {
                return Err(AppError::validation(format!(
                    "cloud provider '{provider_id}' region '{}' lists localized name '{tag}' twice",
                    self.id
                )));
            }
        }
        Ok(())
    }
}

/// Historical per-model cloud catalog entry mapped to a provider, remote model, and optional region
/// during one-time settings migration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyCloudAsrModel {
    pub id: ModelId,
    pub remote_model: String,
    pub region: Option<String>,
    pub legacy_secret_key: Option<String>,
}

/// Catalog description of one cloud speech recognition provider (provider -> model hierarchy).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloudAsrProviderDescriptor {
    pub id: ProviderId,
    pub name: String,
    /// Wire protocol name handled by the cloud ASR adapters.
    pub protocol: String,
    /// Secret store account key shared across all models of this provider.
    pub secret_key: String,
    /// Historical model-scoped secret keys migrated once into [`Self::secret_key`] and deleted.
    pub legacy_secret_keys: Vec<String>,
    /// Historical model-scoped catalog entries migrated once into provider + model settings.
    pub legacy_models: Vec<LegacyCloudAsrModel>,
    /// Default WebSocket endpoint; `None` when endpoints are chosen from [`Self::regions`] or
    /// entered manually.
    pub endpoint: Option<String>,
    /// Selectable regions under this provider, when the service exposes regional endpoints.
    pub regions: Vec<CloudAsrRegion>,
    /// Suggested remote model names offered alongside free-form entry; none is auto-selected.
    pub preset_models: Vec<String>,
    /// Provider-level protocol and capability facts passed through to the cloud ASR engine.
    pub engine_settings: Vec<(String, String)>,
    pub supported_platforms: Vec<PlatformTarget>,
    pub supported_languages: Vec<Language>,
}

impl CloudAsrProviderDescriptor {
    pub fn engine_setting(&self, name: &str) -> Option<&str> {
        self.engine_settings
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    pub fn region(&self, id: &str) -> Option<&CloudAsrRegion> {
        self.regions
            .iter()
            .find(|region| region.id.eq_ignore_ascii_case(id))
    }

    pub fn region_for_endpoint(&self, endpoint: &str) -> Option<&CloudAsrRegion> {
        let trimmed = endpoint.trim();
        self.regions
            .iter()
            .find(|region| region.endpoint == trimmed)
    }

    /// Secret store account key for `region`, falling back to the provider-level key when the
    /// region is omitted or does not declare a region-specific key.
    pub fn secret_key_for_region(&self, region: Option<&str>) -> &str {
        region
            .and_then(|id| self.region(id))
            .and_then(|entry| entry.secret_key.as_deref())
            .unwrap_or(&self.secret_key)
    }

    /// All distinct secret store account keys declared by this provider and its regions.
    pub fn all_secret_keys(&self) -> Vec<&str> {
        let mut keys = vec![self.secret_key.as_str()];
        for region in &self.regions {
            if let Some(key) = region.secret_key.as_deref()
                && !keys.contains(&key)
            {
                keys.push(key);
            }
        }
        keys
    }

    /// Resolves the effective WebSocket endpoint from an explicit override, a named region, or
    /// the provider's single endpoint without picking a region automatically on the user's behalf.
    pub fn resolve_endpoint(
        &self,
        region: Option<&str>,
        endpoint_override: Option<&str>,
    ) -> AppResult<String> {
        if let Some(custom) = endpoint_override
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            validate_ws_url(
                custom,
                &format!("cloud provider '{}' endpoint", self.id.as_str()),
            )?;
            return Ok(custom.to_owned());
        }
        if let Some(region_id) = region.map(str::trim).filter(|value| !value.is_empty()) {
            let found = self.region(region_id).ok_or_else(|| {
                AppError::validation(format!(
                    "cloud provider '{}' has no region '{region_id}'",
                    self.id
                ))
            })?;
            return Ok(found.endpoint.clone());
        }
        if let Some(default_endpoint) = self
            .endpoint
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            return Ok(default_endpoint.to_owned());
        }
        Err(AppError::validation(format!(
            "cloud provider '{}' requires a region or custom endpoint",
            self.id
        )))
    }

    /// Builds a runtime [`ModelDescriptor`] for one chosen remote model and resolved endpoint.
    pub fn to_model_descriptor(
        &self,
        remote_model: &str,
        region: Option<&str>,
        endpoint_override: Option<&str>,
    ) -> AppResult<ModelDescriptor> {
        self.validate()?;
        let model_name = validate_plain_required(
            remote_model,
            &format!("cloud provider '{}' remote model", self.id),
        )?;
        let endpoint = self.resolve_endpoint(region, endpoint_override)?;
        let effective_region = region
            .and_then(|id| self.region(id))
            .filter(|entry| entry.endpoint == endpoint)
            .or_else(|| self.region_for_endpoint(&endpoint))
            .map(|entry| entry.id.as_str());
        let secret_key = self.secret_key_for_region(effective_region);

        let id = match effective_region {
            Some(region_id) => format!("cloud:{}:{region_id}:{model_name}", self.id),
            None if self.endpoint.as_deref().map(str::trim) == Some(endpoint.as_str()) => {
                format!("cloud:{}:{model_name}", self.id)
            }
            None => format!(
                "cloud:{}:custom-{:016x}:{model_name}",
                self.id,
                fnv1a_64(endpoint.as_bytes())
            ),
        };

        let mut engine_settings =
            Vec::with_capacity(self.engine_settings.len() + RESERVED_ENGINE_SETTINGS.len());
        engine_settings.push(("protocol".to_owned(), self.protocol.clone()));
        engine_settings.push(("endpoint".to_owned(), endpoint));
        engine_settings.push(("secretKey".to_owned(), secret_key.to_owned()));
        engine_settings.push(("remoteModel".to_owned(), model_name.clone()));
        engine_settings.extend(self.engine_settings.iter().cloned());

        let descriptor = ModelDescriptor {
            id: ModelId::new(id),
            name: format!("{} · {model_name}", self.name),
            kind: ModelKind::Asr,
            engine: self.id.clone(),
            group: None,
            license: None,
            capabilities: Vec::new(),
            recommended_for: Vec::new(),
            files: Vec::new(),
            provided_by_system: false,
            runs_in_cloud: true,
            named_paths: Vec::new(),
            engine_settings,
            supported_platforms: self.supported_platforms.clone(),
            supported_languages: self.supported_languages.clone(),
        };
        descriptor.validate()?;
        Ok(descriptor)
    }

    /// Builds a descriptor for validating capabilities and protocol settings against one sample
    /// remote model and endpoint.
    pub fn sample_model_descriptor(&self) -> AppResult<ModelDescriptor> {
        let model = self
            .preset_models
            .first()
            .map(String::as_str)
            .unwrap_or("sample-model");
        let endpoint = self
            .endpoint
            .as_deref()
            .or_else(|| self.regions.first().map(|region| region.endpoint.as_str()));
        self.to_model_descriptor(model, None, endpoint)
    }

    pub fn validate(&self) -> AppResult<()> {
        validate_identifier(self.id.as_str(), "cloud provider id")?;
        validate_plain_required(&self.name, &format!("cloud provider '{}' name", self.id))?;
        validate_plain_required(
            &self.protocol,
            &format!("cloud provider '{}' protocol", self.id),
        )?;
        validate_secret_key(
            &self.secret_key,
            &format!("cloud provider '{}' secretKey", self.id),
        )?;

        for (position, legacy_key) in self.legacy_secret_keys.iter().enumerate() {
            validate_secret_key(
                legacy_key,
                &format!("cloud provider '{}' legacySecretKeys", self.id),
            )?;
            if legacy_key == &self.secret_key {
                return Err(AppError::validation(format!(
                    "cloud provider '{}' legacySecretKeys must not repeat secretKey '{legacy_key}'",
                    self.id
                )));
            }
            if self.legacy_secret_keys[..position]
                .iter()
                .any(|other| other == legacy_key)
            {
                return Err(AppError::validation(format!(
                    "cloud provider '{}' lists legacy secret key '{legacy_key}' twice",
                    self.id
                )));
            }
        }

        if let Some(endpoint) = &self.endpoint {
            validate_ws_url(endpoint, &format!("cloud provider '{}' endpoint", self.id))?;
        }
        if self.endpoint.is_none() && self.regions.is_empty() {
            return Err(AppError::validation(format!(
                "cloud provider '{}' must provide an endpoint or at least one region",
                self.id
            )));
        }

        for (position, region) in self.regions.iter().enumerate() {
            region.validate(&self.id)?;
            if self.regions[..position]
                .iter()
                .any(|other| other.id.eq_ignore_ascii_case(&region.id))
            {
                return Err(AppError::validation(format!(
                    "cloud provider '{}' lists region '{}' twice",
                    self.id, region.id
                )));
            }
            if let Some(region_key) = region.secret_key.as_deref() {
                if region_key == self.secret_key {
                    return Err(AppError::validation(format!(
                        "cloud provider '{}' region '{}' secretKey repeats the provider secretKey '{region_key}'",
                        self.id, region.id
                    )));
                }
                if self.legacy_secret_keys.iter().any(|key| key == region_key) {
                    return Err(AppError::validation(format!(
                        "cloud provider '{}' region '{}' secretKey must not repeat a legacy secret key '{region_key}'",
                        self.id, region.id
                    )));
                }
                if self.regions[..position]
                    .iter()
                    .any(|other| other.secret_key.as_deref() == Some(region_key))
                {
                    return Err(AppError::validation(format!(
                        "cloud provider '{}' reuses region secretKey '{region_key}'",
                        self.id
                    )));
                }
            }
        }

        for (position, model) in self.preset_models.iter().enumerate() {
            validate_plain_required(model, &format!("cloud provider '{}' presetModels", self.id))?;
            if model != model.trim() {
                return Err(AppError::validation(format!(
                    "cloud provider '{}' preset model '{model}' must not have surrounding whitespace",
                    self.id
                )));
            }
            if self.preset_models[..position]
                .iter()
                .any(|other| other == model)
            {
                return Err(AppError::validation(format!(
                    "cloud provider '{}' lists preset model '{model}' twice",
                    self.id
                )));
            }
        }

        for (position, legacy) in self.legacy_models.iter().enumerate() {
            if legacy.id.is_empty() {
                return Err(AppError::validation(format!(
                    "cloud provider '{}' has a legacy model with an empty id",
                    self.id
                )));
            }
            validate_plain_required(
                &legacy.remote_model,
                &format!(
                    "cloud provider '{}' legacy model '{}' remoteModel",
                    self.id, legacy.id
                ),
            )?;
            if let Some(region_id) = &legacy.region
                && self.region(region_id).is_none()
            {
                return Err(AppError::validation(format!(
                    "cloud provider '{}' legacy model '{}' references unknown region '{region_id}'",
                    self.id, legacy.id
                )));
            }
            if let Some(legacy_key) = &legacy.legacy_secret_key {
                validate_secret_key(
                    legacy_key,
                    &format!(
                        "cloud provider '{}' legacy model '{}' legacySecretKey",
                        self.id, legacy.id
                    ),
                )?;
                if !self.legacy_secret_keys.iter().any(|key| key == legacy_key) {
                    return Err(AppError::validation(format!(
                        "cloud provider '{}' legacy model '{}' references undeclared legacy secret key '{legacy_key}'",
                        self.id, legacy.id
                    )));
                }
            }
            if self.legacy_models[..position]
                .iter()
                .any(|other| other.id.as_str().eq_ignore_ascii_case(legacy.id.as_str()))
            {
                return Err(AppError::validation(format!(
                    "cloud provider '{}' lists legacy model '{}' twice",
                    self.id, legacy.id
                )));
            }
        }

        if self.supported_platforms.is_empty() {
            return Err(AppError::validation(format!(
                "cloud provider '{}' must specify at least one supported platform",
                self.id
            )));
        }
        let mut platforms = self.supported_platforms.clone();
        platforms.sort();
        platforms.dedup();
        if platforms.len() != self.supported_platforms.len() {
            return Err(AppError::validation(format!(
                "cloud provider '{}' lists a platform twice",
                self.id
            )));
        }

        for (position, (name, _)) in self.engine_settings.iter().enumerate() {
            if name.trim().is_empty() || name != name.trim() {
                return Err(AppError::validation(format!(
                    "cloud provider '{}' engine setting must have a name without surrounding spaces",
                    self.id
                )));
            }
            if RESERVED_ENGINE_SETTINGS.contains(&name.as_str()) {
                return Err(AppError::validation(format!(
                    "cloud provider '{}' engineSettings must not repeat provider field '{name}'",
                    self.id
                )));
            }
            if self.engine_settings[..position]
                .iter()
                .any(|(other, _)| other == name)
            {
                return Err(AppError::validation(format!(
                    "cloud provider '{}' gives the engine setting '{name}' twice",
                    self.id
                )));
            }
        }

        Ok(())
    }
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn validate_identifier(raw: &str, what: &str) -> AppResult<()> {
    let valid = !raw.is_empty()
        && raw == raw.trim()
        && !raw.starts_with('.')
        && !raw.ends_with('.')
        && raw
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_'));
    if !valid {
        return Err(AppError::validation(format!(
            "{what} '{raw}' may only use letters, digits, '.', '-' and '_' without leading or trailing '.'"
        )));
    }
    Ok(())
}

fn validate_plain_required(raw: &str, what: &str) -> AppResult<String> {
    if raw.chars().any(char::is_control) {
        return Err(AppError::validation(format!(
            "{what} must not contain control characters"
        )));
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AppError::validation(format!("{what} must not be empty")));
    }
    Ok(trimmed.to_owned())
}

fn validate_secret_key(raw: &str, what: &str) -> AppResult<()> {
    if raw.trim().is_empty() || raw != raw.trim() || raw.chars().any(char::is_control) {
        return Err(AppError::validation(format!(
            "{what} must be a non-empty plain string without surrounding whitespace"
        )));
    }
    Ok(())
}

fn validate_ws_url(raw: &str, what: &str) -> AppResult<()> {
    if raw.trim().is_empty()
        || raw != raw.trim()
        || raw.chars().any(|ch| ch.is_control() || ch.is_whitespace())
    {
        return Err(AppError::validation(format!(
            "{what} must be a trimmed ws:// or wss:// URL without whitespace or control characters"
        )));
    }
    let Some((scheme, rest)) = raw.split_once("://") else {
        return Err(AppError::validation(format!(
            "{what} must use the ws:// or wss:// scheme"
        )));
    };
    if !matches!(scheme, "ws" | "wss") {
        return Err(AppError::validation(format!(
            "{what} must use the ws:// or wss:// scheme"
        )));
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return Err(AppError::validation(format!(
            "{what} must include a host and must not embed credentials"
        )));
    }
    Ok(())
}
