use std::sync::{Arc, PoisonError};
use std::thread;

use asr_cloud::CloudAsrEngine;
use asr_local::{LocalAsrEngine, ModelBackend};
use dictation_api::AsrEngine;
use dictation_types::{
    AppError, AppResult, ErrorKind, ModelDescriptor, ModelId, ModelInstallState,
};
use engine_worker::isolated_backends;

use super::{Command, Current, LocalSlot, RuntimeEvent, Worker};
use crate::FallbackAsrEngine;
use crate::asr_fallback::format_error_chain;

impl Worker {
    fn backends(&self) -> Vec<Arc<dyn ModelBackend>> {
        #[cfg(test)]
        if let Some(backends) = &self.overrides.backends {
            return backends.clone();
        }
        #[cfg(test)]
        if let Some(specs) = &self.overrides.specs {
            return engine_worker::isolated_backends_for(specs.iter().cloned(), &self.deps.workers);
        }
        isolated_backends(&self.deps.workers)
    }

    pub(super) fn lookup_asr<'a>(
        &'a self,
        model_id: &ModelId,
        cloud_overrides: &'a [ModelDescriptor],
    ) -> Option<&'a ModelDescriptor> {
        if let Some(cloud) = cloud_overrides.iter().find(|entry| &entry.id == model_id) {
            return Some(cloud);
        }
        if let Some(cloud) = self
            .setup
            .as_ref()
            .and_then(|setup| setup.cloud_asrs.iter().find(|entry| &entry.id == model_id))
        {
            return Some(cloud);
        }
        self.deps.catalog.get(model_id)
    }

    fn has_cloud_secret(&self, descriptor: &ModelDescriptor) -> bool {
        let Ok(spec) = asr_cloud::parse_model_spec(descriptor) else {
            return false;
        };
        let Some(secrets) = &self.deps.secrets else {
            return false;
        };
        secrets
            .get_secret(&spec.secret_key)
            .ok()
            .flatten()
            .is_some_and(|secret| !secret.is_empty())
    }

    fn build_cloud_engine(&self, descriptor: ModelDescriptor) -> AppResult<Arc<dyn AsrEngine>> {
        let spec = asr_cloud::parse_model_spec(&descriptor)?;
        let secrets = self.deps.secrets.as_ref().ok_or_else(|| {
            AppError::unsupported(format!(
                "credential storage is not available for cloud model {}",
                descriptor.id
            ))
        })?;
        let has_secret = secrets
            .get_secret(&spec.secret_key)?
            .is_some_and(|secret| !secret.is_empty());
        if !has_secret {
            return Err(AppError::secret_missing(format!(
                "missing API credential under secret key '{}' for model {}",
                spec.secret_key, descriptor.id
            )));
        }
        #[cfg(test)]
        if let Some(factory) = &self.overrides.cloud_engine_factory {
            return factory(
                descriptor,
                Arc::clone(secrets),
                Arc::clone(&self.clock),
                self.deps.cloud_config.clone(),
            );
        }
        Ok(Arc::new(CloudAsrEngine::new(
            descriptor,
            Arc::clone(secrets),
            Arc::clone(&self.clock),
            self.deps.cloud_config.clone(),
        )?))
    }

    fn check_cloud_primary_ready(&self, descriptor: &ModelDescriptor) -> Option<RuntimeEvent> {
        let spec = match asr_cloud::parse_model_spec(descriptor) {
            Ok(spec) => spec,
            Err(error) => return Some(RuntimeEvent::ModelUnavailable(error)),
        };
        let Some(secrets) = &self.deps.secrets else {
            return Some(RuntimeEvent::ModelUnavailable(AppError::unsupported(
                format!(
                    "credential storage is not available for cloud model {}",
                    descriptor.id
                ),
            )));
        };
        match secrets.get_secret(&spec.secret_key) {
            Ok(Some(secret)) if !secret.is_empty() => None,
            Ok(_) => Some(RuntimeEvent::StartFailed(AppError::secret_missing(
                format!("missing API credential for cloud model {}", descriptor.id),
            ))),
            Err(error) => Some(RuntimeEvent::StartFailed(error)),
        }
    }

    /// Checks whether the active primary model is ready to start dictation, distinguishing
    /// missing cloud credentials (`StartFailed`), corrupted files or primary setup failures
    /// (`ModelUnavailable`), and an unselected or uninstalled local model (`ModelMissing`).
    pub(super) fn ensure_primary_ready(&self) -> Option<RuntimeEvent> {
        let Some(current) = &self.current else {
            if let Some(error) = &self.primary_setup_error {
                return Some(if error.kind == ErrorKind::SecretMissing {
                    RuntimeEvent::StartFailed(error.clone())
                } else {
                    RuntimeEvent::ModelUnavailable(error.clone())
                });
            }
            if let Some(error) = self.missing_cloud_secret_error() {
                return Some(RuntimeEvent::StartFailed(error));
            }
            return Some(RuntimeEvent::ModelMissing);
        };
        let primary = &current.models[0];
        if let Some(descriptor) = self.lookup_asr(primary, &current.cloud_descriptors)
            && descriptor.runs_in_cloud
        {
            return self.check_cloud_primary_ready(descriptor);
        }
        let state = self
            .deps
            .models
            .get_status(primary)
            .ok()
            .flatten()
            .map(|status| status.state);
        match state {
            Some(ModelInstallState::NeedsSecret) => {
                Some(RuntimeEvent::StartFailed(AppError::secret_missing(
                    format!("missing API credential for cloud model {primary}"),
                )))
            }
            Some(ModelInstallState::Corrupted { reason }) => Some(RuntimeEvent::ModelUnavailable(
                AppError::model(format!("speech model {primary} is corrupted: {reason}")),
            )),
            Some(state) if state.is_installed() => {
                let loaded = current
                    .local_engines
                    .iter()
                    .find(|slot| &slot.model == primary)
                    .is_some_and(|slot| slot.engine.is_loaded());
                let preload_error = (!loaded).then(|| {
                    self.preload_failures
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .get(primary)
                });
                if let Some(Some(error)) = preload_error {
                    self.preload_primary_local_if_unloaded();
                    return Some(if error.kind == ErrorKind::SecretMissing {
                        RuntimeEvent::StartFailed(error)
                    } else {
                        RuntimeEvent::ModelUnavailable(error)
                    });
                }
                None
            }
            _ => Some(RuntimeEvent::ModelMissing),
        }
    }

    pub(super) fn clear_preload_failure(&self, model: &ModelId) {
        self.preload_failures
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear_model(model);
        if !self.immediate_unload_enabled()
            && self
                .current
                .as_ref()
                .is_some_and(|current| current.models.first() == Some(model))
        {
            self.preload_primary_local_if_unloaded();
        }
    }

    pub(super) fn preload_primary_local_if_unloaded(&self) {
        if let Some(current) = &self.current
            && let Some(primary_local) = current
                .local_engines
                .iter()
                .find(|slot| slot.model == current.models[0])
            && !primary_local.engine.is_loaded()
        {
            self.preload(
                Arc::clone(&primary_local.engine),
                primary_local.model.clone(),
            );
        }
    }

    /// Checks whether the configured primary cloud model is blocked by a missing API credential
    /// when no active pipeline could be built during `configure`.
    fn missing_cloud_secret_error(&self) -> Option<AppError> {
        let setup = self.setup.as_ref()?;
        let model_id = setup.settings.asr_model_order().into_iter().next()?;
        let descriptor = self.lookup_asr(&model_id, &setup.cloud_asrs)?;
        if !descriptor.runs_in_cloud {
            return None;
        }
        if let Ok(Some(status)) = self.deps.models.get_status(&model_id)
            && status.state == ModelInstallState::NeedsSecret
        {
            return Some(AppError::secret_missing(format!(
                "missing API credential for cloud model {model_id}"
            )));
        }
        if let Ok(spec) = asr_cloud::parse_model_spec(descriptor)
            && let Some(secrets) = &self.deps.secrets
            && matches!(secrets.has_secret(&spec.secret_key), Ok(false))
        {
            return Some(AppError::secret_missing(format!(
                "missing API credential under secret key '{}' for model {model_id}",
                spec.secret_key
            )));
        }
        None
    }

    /// Returns whether any backup model gained or lost availability (cloud API credential or
    /// local model installation) since `current` was built, so re-configuring updates the chain.
    pub(super) fn backup_availability_changed(
        &self,
        current: &Current,
        cloud_overrides: &[ModelDescriptor],
    ) -> bool {
        for model_id in current.models.iter().skip(1) {
            let Some(descriptor) = self.lookup_asr(model_id, cloud_overrides) else {
                continue;
            };
            let is_active = current.active_models.contains(model_id);
            if descriptor.runs_in_cloud {
                if self.has_cloud_secret(descriptor) != is_active {
                    return true;
                }
            } else if !descriptor.provided_by_system {
                let installed = self
                    .deps
                    .models
                    .get_status(model_id)
                    .ok()
                    .flatten()
                    .is_some_and(|status| status.state.is_installed());
                if installed != is_active {
                    return true;
                }
            }
        }
        false
    }

    fn build_engine(
        &self,
        model_id: &ModelId,
        cloud_overrides: &[ModelDescriptor],
        backends: &[Arc<dyn ModelBackend>],
        require_installed: bool,
    ) -> AppResult<(Arc<dyn AsrEngine>, Option<LocalSlot>)> {
        let descriptor = self
            .lookup_asr(model_id, cloud_overrides)
            .cloned()
            .ok_or_else(|| {
                AppError::not_found(format!("model {model_id} is not in the catalog"))
            })?;
        if descriptor.runs_in_cloud {
            return Ok((self.build_cloud_engine(descriptor)?, None));
        }
        if require_installed && !descriptor.provided_by_system {
            let installed = self
                .deps
                .models
                .get_status(model_id)?
                .is_some_and(|status| status.state.is_installed());
            if !installed {
                return Err(AppError::model(format!(
                    "backup speech model {model_id} is not installed"
                )));
            }
        }
        let backend = backends
            .iter()
            .find(|backend| backend.engine_id() == descriptor.engine)
            .cloned()
            .ok_or_else(|| {
                AppError::unsupported(format!("no engine runs model {model_id} on this machine"))
            })?;
        let local = Arc::new(LocalAsrEngine::new(
            backend,
            Arc::clone(&self.deps.models),
            Arc::clone(&self.clock),
            descriptor,
            self.deps.recognition.clone(),
        )?);
        let slot = LocalSlot {
            model: model_id.clone(),
            engine: Arc::clone(&local),
        };
        Ok((local, Some(slot)))
    }

    /// Builds the ordered ASR engine chain (handing it to [`FallbackAsrEngine`]), wires the
    /// pipeline, and preloads the primary model when it runs locally. Only a failure on the
    /// primary model aborts setup; unusable or uninstalled backup models are skipped and logged.
    pub(super) fn set_up_models(
        &self,
        model_ids: &[ModelId],
        cloud_overrides: &[ModelDescriptor],
    ) -> AppResult<Current> {
        let backends = self.backends();
        let mut engines: Vec<(ModelId, Arc<dyn AsrEngine>)> = Vec::with_capacity(model_ids.len());
        let mut active_models: Vec<ModelId> = Vec::with_capacity(model_ids.len());
        let mut local_engines = Vec::new();

        let (primary_engine, primary_slot) =
            self.build_engine(&model_ids[0], cloud_overrides, &backends, false)?;
        let primary_sample_rate_hz = primary_engine.capabilities().sample_rate_hz;
        engines.push((model_ids[0].clone(), primary_engine));
        active_models.push(model_ids[0].clone());
        if let Some(slot) = primary_slot {
            local_engines.push(slot);
        }

        for model_id in model_ids.iter().skip(1) {
            match self.build_engine(model_id, cloud_overrides, &backends, true) {
                Ok((engine, slot)) => {
                    let rate = engine.capabilities().sample_rate_hz;
                    if rate != primary_sample_rate_hz {
                        log::warn!(
                            target: "runtime",
                            "Backup speech model {model_id} expects {rate} Hz instead of \
                             {primary_sample_rate_hz} Hz; skipping"
                        );
                        continue;
                    }
                    engines.push((model_id.clone(), engine));
                    active_models.push(model_id.clone());
                    if let Some(slot) = slot {
                        local_engines.push(slot);
                    }
                }
                Err(error) => {
                    log::warn!(
                        target: "runtime",
                        "Backup speech model {model_id} could not be set up and will be skipped \
                         (kind={}): {}",
                        error.kind.code(),
                        format_error_chain(&error)
                    );
                }
            }
        }

        let composite: Arc<dyn AsrEngine> = Arc::new(FallbackAsrEngine::new_with_model_ids(
            engines,
            Arc::clone(&self.clock),
            self.deps.config.asr_fallback.clone(),
        )?);
        let caps = composite.capabilities();
        let pipeline = self.rebuild_pipeline(Arc::clone(&composite))?;
        if !self.immediate_unload_enabled()
            && let Some(primary_local) =
                local_engines.iter().find(|slot| slot.model == model_ids[0])
        {
            self.preload(
                Arc::clone(&primary_local.engine),
                primary_local.model.clone(),
            );
        }
        Ok(Current {
            models: model_ids.to_vec(),
            cloud_descriptors: cloud_overrides.to_vec(),
            active_models,
            engine: composite,
            local_engines,
            pipeline,
            sample_rate_hz: caps.sample_rate_hz,
        })
    }

    /// Loading takes seconds, so it starts as soon as the model is chosen, not at the first
    /// dictation. An uninstalled model fails here and is reported when dictation is asked for.
    pub(super) fn preload(&self, engine: Arc<LocalAsrEngine>, model: ModelId) {
        let models = Arc::clone(&self.deps.models);
        let listener = Arc::clone(&self.listener);
        let preload_failures = Arc::clone(&self.preload_failures);
        let commands = self.commands.clone();
        let generation = preload_failures
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .begin(&model);
        thread::spawn(move || {
            let installed = models
                .get_status(&model)
                .ok()
                .flatten()
                .is_some_and(|status| status.state.is_installed());
            if !installed {
                return;
            }
            match engine.load() {
                Ok(()) => {
                    preload_failures
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .record_success(&model, generation);
                    listener(&RuntimeEvent::ModelLoaded(model));
                    let _ = commands.send(Command::PreloadFinished);
                }
                Err(error) => {
                    preload_failures
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .record_failure(&model, generation, error.clone());
                    listener(&RuntimeEvent::Failed(error));
                }
            }
        });
    }
}
