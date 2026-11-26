use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use dictation_api::{LlmEngine, ModelStore, SecretStore};
use dictation_types::{
    AppError, AppResult, Language, LlmCaps, ModelDescriptor, ModelKind, PlatformTarget, ProviderId,
};
use llm_cloud::{CloudLlmConfig, CloudLlmEngine};
use llm_local::{
    Availability, LanguagePairStatusItem, LlamaCppLlmSpec, LlmLocalConfig, OsVersion,
    SubprocessCommand, SubprocessLlmEngine, SubprocessTranslationEngine, TranslationAvailability,
    TranslationUnavailableReason, UnavailableReason, current_macos_version,
    minimum_system_helper_macos_version, parse_llama_cpp_spec,
};
use model_store::ModelCatalog;

pub const SYSTEM_LLM_ENGINE: &str = "system-llm";
pub const SYSTEM_TRANSLATE_ENGINE: &str = "system-translate";

/// Why a language model from the catalog cannot be used on this machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LlmUnavailableKind {
    /// The helper executable for this model's engine is not bundled beside the app.
    HelperMissing,
    /// Host operating system version is below what the helper requires.
    UnsupportedOsVersion,
    /// Host operating system version is below what macOS System Translation requires.
    SystemTranslationUnsupportedOsVersion,
    /// Required system capability or setting is turned off.
    FeatureDisabled,
    /// Machine hardware cannot run the language model.
    UnsupportedHardware,
    /// Model assets are not downloaded, prepared, or ready yet.
    ModelNotReady,
    /// Required cloud API credential is not stored yet.
    SecretMissing,
    /// Unavailability cause not covered by the variants above, or a failed availability probe.
    Other,
}

impl From<UnavailableReason> for LlmUnavailableKind {
    fn from(reason: UnavailableReason) -> Self {
        match reason {
            UnavailableReason::UnsupportedOsVersion => Self::UnsupportedOsVersion,
            UnavailableReason::FeatureDisabled => Self::FeatureDisabled,
            UnavailableReason::UnsupportedHardware => Self::UnsupportedHardware,
            UnavailableReason::ModelNotReady => Self::ModelNotReady,
            UnavailableReason::Other => Self::Other,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LlmAvailability {
    Available,
    Unavailable {
        kind: LlmUnavailableKind,
        /// English diagnostic detail for logs only.
        detail: Option<String>,
    },
}

impl LlmAvailability {
    pub fn is_available(&self) -> bool {
        matches!(self, Self::Available)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LlmModelAvailability {
    pub descriptor: ModelDescriptor,
    pub availability: LlmAvailability,
}

#[derive(Clone)]
pub(crate) enum LocalSubprocess {
    Llm(Arc<SubprocessLlmEngine>),
    Translation(Arc<SubprocessTranslationEngine>),
}

impl LocalSubprocess {
    pub(crate) fn interrupt(&self) {
        match self {
            Self::Llm(engine) => engine.interrupt(),
            Self::Translation(engine) => engine.interrupt(),
        }
    }

    pub(crate) fn close(&self) {
        match self {
            Self::Llm(engine) => engine.close(),
            Self::Translation(engine) => engine.close(),
        }
    }

    pub(crate) fn connect(&self) -> Result<ConnectedLlm, LlmUnavailableError> {
        match self {
            Self::Llm(engine) => match engine.check_availability() {
                Ok(Availability::Available) => Ok(ConnectedLlm {
                    engine: Arc::clone(engine) as Arc<dyn LlmEngine>,
                    subprocess: Some(Self::Llm(Arc::clone(engine))),
                }),
                Ok(Availability::Unavailable { reason, detail }) => {
                    Err((LlmUnavailableKind::from(reason), detail))
                }
                Err(error) => Err((LlmUnavailableKind::Other, Some(error.message))),
            },
            Self::Translation(engine) => match engine.check_availability() {
                Ok(TranslationAvailability::Available { .. }) => Ok(ConnectedLlm {
                    engine: Arc::clone(engine) as Arc<dyn LlmEngine>,
                    subprocess: Some(Self::Translation(Arc::clone(engine))),
                }),
                Ok(TranslationAvailability::Unavailable { reason, detail }) => {
                    let kind = match reason {
                        TranslationUnavailableReason::UnsupportedOsVersion => {
                            LlmUnavailableKind::SystemTranslationUnsupportedOsVersion
                        }
                        TranslationUnavailableReason::Other => LlmUnavailableKind::Other,
                    };
                    Err((kind, detail))
                }
                Err(error) => Err((LlmUnavailableKind::Other, Some(error.message))),
            },
        }
    }
}

pub(crate) struct ConnectedLlm {
    pub(crate) engine: Arc<dyn LlmEngine>,
    pub(crate) subprocess: Option<LocalSubprocess>,
}

pub(crate) enum PreparedLlm {
    Ready(ConnectedLlm),
    LocalSubprocess(LocalSubprocess),
}

type LlmUnavailableError = (LlmUnavailableKind, Option<String>);

/// Validates an HTTP language-model entry and confirms its credential exists when declared,
/// without contacting the remote service or starting an HTTP worker thread.
fn check_cloud_llm_ready(
    descriptor: &ModelDescriptor,
    secrets: Option<&Arc<dyn SecretStore>>,
) -> Result<Option<Arc<dyn SecretStore>>, LlmUnavailableError> {
    let spec = llm_cloud::parse_model_spec(descriptor)
        .map_err(|error| (LlmUnavailableKind::Other, Some(error.message)))?;
    let Some(secret_key) = spec.secret_key.as_deref() else {
        if spec.secret_optional {
            return Ok(None);
        }
        return Err((
            LlmUnavailableKind::SecretMissing,
            Some(format!(
                "missing API credential key configuration for model {}",
                descriptor.id
            )),
        ));
    };
    let Some(secrets) = secrets else {
        return Err((
            LlmUnavailableKind::Other,
            Some(format!(
                "credential storage is not available for cloud language model {}",
                descriptor.id
            )),
        ));
    };
    match secrets.has_secret(secret_key) {
        Ok(true) => Ok(Some(Arc::clone(secrets))),
        Ok(false) => Err((
            LlmUnavailableKind::SecretMissing,
            Some(format!(
                "missing API credential under secret key '{secret_key}' for model {}",
                descriptor.id
            )),
        )),
        Err(error) => Err((LlmUnavailableKind::Other, Some(error.message))),
    }
}

/// Validates a downloadable local language model and confirms its helper, compute provider, and
/// weight files exist without spawning the helper or loading multi-gigabyte weights into memory.
fn check_downloadable_local_llm_ready(
    descriptor: &ModelDescriptor,
    helpers: &BTreeMap<ProviderId, SubprocessCommand>,
    local_config: &LlmLocalConfig,
    models: Option<&Arc<dyn ModelStore>>,
) -> Result<(LlamaCppLlmSpec, SubprocessCommand, PathBuf), (LlmUnavailableKind, Option<String>)> {
    let spec = parse_llama_cpp_spec(descriptor)
        .map_err(|error| (LlmUnavailableKind::Other, Some(error.message)))?;
    let Some(helper) = helpers.get(&descriptor.engine) else {
        return Err((
            LlmUnavailableKind::HelperMissing,
            Some(format!(
                "helper for engine {} is not present",
                descriptor.engine
            )),
        ));
    };
    local_config
        .execution_provider_for(&descriptor.engine)
        .map_err(|error| (LlmUnavailableKind::Other, Some(error.message)))?;
    let Some(models) = models else {
        return Err((
            LlmUnavailableKind::ModelNotReady,
            Some(format!(
                "model store is not available to locate local language model {}",
                descriptor.id
            )),
        ));
    };
    let installed_dir = match models.local_path(&descriptor.id) {
        Ok(Some(dir)) => dir,
        Ok(None) => {
            return Err((
                LlmUnavailableKind::ModelNotReady,
                Some(format!(
                    "local language model {} is not installed",
                    descriptor.id
                )),
            ));
        }
        Err(error) => return Err((LlmUnavailableKind::Other, Some(error.message))),
    };
    let weight_path = spec.model_path(&installed_dir);
    if !weight_path.is_file() {
        return Err((
            LlmUnavailableKind::ModelNotReady,
            Some(format!(
                "weight file '{}' for local language model {} is missing",
                weight_path.display(),
                descriptor.id
            )),
        ));
    }
    Ok((spec, helper.clone(), installed_dir))
}

/// Validates and constructs a system-provided local subprocess engine without spawning it.
fn prepare_system_llm(
    descriptor: &ModelDescriptor,
    helpers: &BTreeMap<ProviderId, SubprocessCommand>,
    local_config: &LlmLocalConfig,
    host_macos_version: Option<OsVersion>,
) -> Result<LocalSubprocess, LlmUnavailableError> {
    let Some(command) = helpers.get(&descriptor.engine) else {
        return Err((
            LlmUnavailableKind::HelperMissing,
            Some(format!(
                "helper for engine {} is not present",
                descriptor.engine
            )),
        ));
    };
    if descriptor.engine.as_str() == SYSTEM_TRANSLATE_ENGINE {
        let engine = Arc::new(
            SubprocessTranslationEngine::new(
                descriptor.engine.clone(),
                command.clone(),
                local_config.clone(),
            )
            .map_err(|error| (LlmUnavailableKind::Other, Some(error.message)))?
            .with_host_macos_version(host_macos_version),
        );
        return Ok(LocalSubprocess::Translation(engine));
    }

    let mut raw_engine = SubprocessLlmEngine::new(
        descriptor.engine.clone(),
        LlmCaps::new(true, true),
        command.clone(),
        local_config.clone(),
    )
    .map_err(|error| (LlmUnavailableKind::Other, Some(error.message)))?;
    if descriptor.engine.as_str() == SYSTEM_LLM_ENGINE {
        raw_engine = raw_engine
            .with_minimum_macos_version(minimum_system_helper_macos_version())
            .with_host_macos_version(host_macos_version);
    }
    Ok(LocalSubprocess::Llm(Arc::new(raw_engine)))
}

/// Validates and constructs a downloadable local subprocess language-model engine without
/// spawning the helper or loading model weights into memory.
fn prepare_downloadable_local_llm(
    descriptor: &ModelDescriptor,
    helpers: &BTreeMap<ProviderId, SubprocessCommand>,
    local_config: &LlmLocalConfig,
    models: Option<&Arc<dyn ModelStore>>,
) -> Result<LocalSubprocess, LlmUnavailableError> {
    let (spec, helper, installed_dir) =
        check_downloadable_local_llm_ready(descriptor, helpers, local_config, models)?;
    let device = local_config
        .execution_provider_for(&descriptor.engine)
        .map_err(|error| (LlmUnavailableKind::Other, Some(error.message)))?;
    let mut args = helper.args.clone();
    let model_args = spec
        .helper_args(
            &installed_dir,
            device,
            local_config.threads(),
            local_config.penalty_last_n,
        )
        .map_err(|error| (LlmUnavailableKind::Other, Some(error.message)))?;
    args.extend(model_args);
    let command = SubprocessCommand::new(helper.program).with_args(args);
    let engine = Arc::new(
        SubprocessLlmEngine::new(
            descriptor.engine.clone(),
            spec.capabilities(),
            command,
            local_config.for_model_load(),
        )
        .map_err(|error| (LlmUnavailableKind::Other, Some(error.message)))?,
    );
    Ok(LocalSubprocess::Llm(engine))
}

/// Prepares a language-model engine for `descriptor` without blocking on local subprocess
/// spawning. Cloud HTTP models return `Ready` immediately; local subprocess models return
/// `LocalSubprocess` so the caller can spawn and probe them off the worker thread.
pub(crate) fn prepare_llm_model(
    descriptor: &ModelDescriptor,
    helpers: &BTreeMap<ProviderId, SubprocessCommand>,
    local_config: &LlmLocalConfig,
    models: Option<&Arc<dyn ModelStore>>,
    secrets: Option<&Arc<dyn SecretStore>>,
    cloud_config: &CloudLlmConfig,
) -> Result<PreparedLlm, LlmUnavailableError> {
    if descriptor.kind != ModelKind::Llm {
        return Err((
            LlmUnavailableKind::Other,
            Some(format!("model {} is not a language model", descriptor.id)),
        ));
    }
    if descriptor.runs_in_cloud {
        let engine = match check_cloud_llm_ready(descriptor, secrets)? {
            Some(secrets) => CloudLlmEngine::new(descriptor.clone(), secrets, cloud_config.clone()),
            None => CloudLlmEngine::new_without_secrets(descriptor.clone(), cloud_config.clone()),
        }
        .map_err(|error| (LlmUnavailableKind::Other, Some(error.message)))?;
        return Ok(PreparedLlm::Ready(ConnectedLlm {
            engine: Arc::new(engine),
            subprocess: None,
        }));
    }
    let subprocess = if descriptor.provided_by_system {
        prepare_system_llm(descriptor, helpers, local_config, current_macos_version())?
    } else {
        prepare_downloadable_local_llm(descriptor, helpers, local_config, models)?
    };
    Ok(PreparedLlm::LocalSubprocess(subprocess))
}

/// Checks whether a single catalog language-model entry can run on this machine.
///
/// Cloud entries verify their catalog specification and credential presence locally without
/// sending network requests. Downloadable local entries verify their catalog specification,
/// bundled helper, compute provider, and installed weight files without loading weights into
/// memory.
pub fn check_llm_model(
    descriptor: &ModelDescriptor,
    helpers: &BTreeMap<ProviderId, SubprocessCommand>,
    local_config: &LlmLocalConfig,
    models: Option<&Arc<dyn ModelStore>>,
    secrets: Option<&Arc<dyn SecretStore>>,
) -> LlmAvailability {
    check_llm_model_for_macos_version(
        descriptor,
        helpers,
        local_config,
        models,
        secrets,
        current_macos_version(),
    )
}

/// Like [`check_llm_model`], accepting an explicit host macOS version for testing version gating.
pub fn check_llm_model_for_macos_version(
    descriptor: &ModelDescriptor,
    helpers: &BTreeMap<ProviderId, SubprocessCommand>,
    local_config: &LlmLocalConfig,
    models: Option<&Arc<dyn ModelStore>>,
    secrets: Option<&Arc<dyn SecretStore>>,
    host_macos_version: Option<OsVersion>,
) -> LlmAvailability {
    if descriptor.kind != ModelKind::Llm {
        return LlmAvailability::Unavailable {
            kind: LlmUnavailableKind::Other,
            detail: Some(format!("model {} is not a language model", descriptor.id)),
        };
    }
    let result = if descriptor.runs_in_cloud {
        check_cloud_llm_ready(descriptor, secrets).map(|_| ())
    } else if descriptor.provided_by_system {
        prepare_system_llm(descriptor, helpers, local_config, host_macos_version)
            .and_then(|subprocess| subprocess.connect())
            .map(|_| ())
    } else {
        check_downloadable_local_llm_ready(descriptor, helpers, local_config, models).map(|_| ())
    };
    match result {
        Ok(()) => LlmAvailability::Available,
        Err((kind, detail)) => LlmAvailability::Unavailable { kind, detail },
    }
}

/// Lists language-model entries in `catalog` (filtered to `platform` when known) together with
/// each entry's availability.
pub fn list_llm_availability(
    catalog: &ModelCatalog,
    platform: Option<PlatformTarget>,
    helpers: &BTreeMap<ProviderId, SubprocessCommand>,
    local_config: &LlmLocalConfig,
    models: Option<&Arc<dyn ModelStore>>,
    secrets: Option<&Arc<dyn SecretStore>>,
) -> Vec<LlmModelAvailability> {
    list_llm_availability_for_macos_version(
        catalog,
        platform,
        helpers,
        local_config,
        models,
        secrets,
        current_macos_version(),
    )
}

/// Like [`list_llm_availability`], accepting an explicit host macOS version for testing.
pub fn list_llm_availability_for_macos_version(
    catalog: &ModelCatalog,
    platform: Option<PlatformTarget>,
    helpers: &BTreeMap<ProviderId, SubprocessCommand>,
    local_config: &LlmLocalConfig,
    models: Option<&Arc<dyn ModelStore>>,
    secrets: Option<&Arc<dyn SecretStore>>,
    host_macos_version: Option<OsVersion>,
) -> Vec<LlmModelAvailability> {
    catalog
        .entries()
        .iter()
        .filter(|entry| entry.kind == ModelKind::Llm)
        .filter(|entry| platform.is_none_or(|current| entry.supported_platforms.contains(&current)))
        .map(|entry| LlmModelAvailability {
            descriptor: entry.clone(),
            availability: check_llm_model_for_macos_version(
                entry,
                helpers,
                local_config,
                models,
                secrets,
                host_macos_version,
            ),
        })
        .collect()
}

/// Performs a read-only check of offline language-pack status for each source language against
/// `target_language` via the bundled `system-translate` helper. Never initiates downloads.
pub fn check_system_translation_pairs(
    helpers: &BTreeMap<ProviderId, SubprocessCommand>,
    local_config: &LlmLocalConfig,
    source_languages: &[Language],
    target_language: &Language,
) -> AppResult<Vec<LanguagePairStatusItem>> {
    check_system_translation_pairs_for_macos_version(
        helpers,
        local_config,
        source_languages,
        target_language,
        current_macos_version(),
    )
}

/// Like [`check_system_translation_pairs`], accepting an explicit host macOS version for testing.
pub fn check_system_translation_pairs_for_macos_version(
    helpers: &BTreeMap<ProviderId, SubprocessCommand>,
    local_config: &LlmLocalConfig,
    source_languages: &[Language],
    target_language: &Language,
    host_macos_version: Option<OsVersion>,
) -> AppResult<Vec<LanguagePairStatusItem>> {
    let provider = ProviderId::new(SYSTEM_TRANSLATE_ENGINE);
    let Some(command) = helpers.get(&provider) else {
        return Err(AppError::unsupported(
            "system translation helper is not present on this platform",
        ));
    };
    let engine = SubprocessTranslationEngine::new(provider, command.clone(), local_config.clone())?
        .with_host_macos_version(host_macos_version);
    engine.check_language_pairs(source_languages, target_language)
}
