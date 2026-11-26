use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use dictation_api::LlmEngine;
use dictation_types::{LlmCapability, ModelDescriptor, ModelId, ModelKind, PromptVariable};
use pipeline::DictationState;

use super::llm_lifecycle::{ActiveLlm, LlmConnectError, LlmLoadedOutcome, PendingLlm};
use super::llm_router::RoutedLlmEngine;
use super::{DictationSetup, RuntimeEvent, Worker};
use crate::LlmUnavailableKind;
use crate::llm::{LocalSubprocess, PreparedLlm};

enum ConnectOutcome {
    Connected(Box<ActiveLlm>),
    Loading,
    Failed(LlmConnectError),
}

pub(super) enum ReconnectOutcome {
    Connected,
    AlreadyLoading,
    Loading {
        previous_error: Option<LlmConnectError>,
    },
    Failed(LlmConnectError),
}

impl Worker {
    pub(super) fn lookup_llm_in<'a>(
        &'a self,
        custom_llms: &'a [ModelDescriptor],
        model_id: &ModelId,
    ) -> Option<&'a ModelDescriptor> {
        custom_llms
            .iter()
            .find(|descriptor| descriptor.kind == ModelKind::Llm && &descriptor.id == model_id)
            .or_else(|| self.deps.catalog.get(model_id))
    }

    pub(super) fn lookup_llm(&self, model_id: &ModelId) -> Option<&ModelDescriptor> {
        let custom = self
            .setup
            .as_ref()
            .map(|setup| setup.custom_llms.as_slice())
            .unwrap_or(&[]);
        self.lookup_llm_in(custom, model_id)
    }

    fn model_supports_capability_in(
        &self,
        custom_llms: &[ModelDescriptor],
        model_id: &ModelId,
        capability: LlmCapability,
    ) -> bool {
        self.lookup_llm_in(custom_llms, model_id)
            .is_some_and(|descriptor| descriptor.supports_capability(capability))
    }

    pub(super) fn model_supports_capability(
        &self,
        model_id: &ModelId,
        capability: LlmCapability,
    ) -> bool {
        self.lookup_llm(model_id)
            .is_some_and(|descriptor| descriptor.supports_capability(capability))
    }

    /// Connects, starts background loading for, or disconnects every language model needed by
    /// correction or configured modes. Returns true when the set of synchronously connected
    /// engines changed and any existing pipeline must be rebuilt with the updated
    /// `PipelineDeps::llm`.
    pub(super) fn configure_llms(&mut self, setup: &DictationSetup) -> bool {
        let mut desired = BTreeSet::new();
        if setup.correction_prompt.is_some()
            && let Some(model_id) = &setup.settings.llm_model_id
        {
            if self.model_supports_capability_in(
                &setup.custom_llms,
                model_id,
                LlmCapability::Correct,
            ) {
                desired.insert(model_id.clone());
            } else {
                log::warn!(
                    target: "runtime",
                    "Language model {model_id} does not declare the 'correct' capability; skipping connection for correction"
                );
            }
        }
        for mode_setup in &setup.modes {
            if mode_setup.mode.llm.is_some()
                && let Some(model_id) = &mode_setup.llm_model_id
            {
                let required = mode_setup.required_capability.or_else(|| {
                    mode_setup
                        .mode
                        .uses(PromptVariable::TargetLanguage)
                        .then_some(LlmCapability::Translate)
                });
                if required.is_none_or(|cap| {
                    self.model_supports_capability_in(&setup.custom_llms, model_id, cap)
                }) {
                    desired.insert(model_id.clone());
                } else if let Some(cap) = required {
                    log::warn!(
                        target: "runtime",
                        "Language model {model_id} does not declare the '{}' capability; skipping connection for mode '{}'",
                        cap.as_str(),
                        mode_setup.mode.id
                    );
                }
            }
        }

        let cancelled_pending: Vec<ModelId> = self
            .pending_llms
            .iter()
            .filter(|(id, pending)| {
                !desired.contains(*id)
                    || self.lookup_llm_in(&setup.custom_llms, id) != Some(&pending.descriptor)
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in cancelled_pending {
            if let Some(pending) = self.pending_llms.remove(&id) {
                pending.cancel();
            }
        }

        let mut changed = false;
        let removed_ids: Vec<ModelId> = self
            .llms
            .keys()
            .filter(|id| !desired.contains(*id))
            .cloned()
            .collect();
        for id in removed_ids {
            if let Some(active) = self.llms.remove(&id) {
                active.stop_subprocess();
                changed = true;
            }
        }

        let stale: Vec<ModelId> = self
            .llms
            .iter()
            .filter(|(id, active)| {
                let latest = self.lookup_llm_in(&setup.custom_llms, id);
                if active
                    .descriptor
                    .as_ref()
                    .is_some_and(|snapshot| latest != Some(snapshot))
                {
                    return true;
                }
                if !(active.runs_in_cloud || active.downloadable_local) {
                    return false;
                }
                !latest.is_some_and(|descriptor| {
                    crate::llm::check_llm_model(
                        descriptor,
                        &self.deps.llm_helpers,
                        &self.deps.llm_config,
                        Some(&self.deps.models),
                        self.deps.secrets.as_ref(),
                    )
                    .is_available()
                })
            })
            .map(|(id, _)| id.clone())
            .collect();
        for id in stale {
            if let Some(active) = self.llms.remove(&id) {
                active.stop_subprocess();
                changed = true;
            }
        }

        self.unloaded_llms.clear();
        self.llm_errors.retain(|id, _| desired.contains(id));

        for id in desired {
            if self.llms.contains_key(&id) || self.pending_llms.contains_key(&id) {
                continue;
            }
            match self.connect_or_start_llm(&setup.custom_llms, &id) {
                ConnectOutcome::Connected(active) => {
                    self.llm_errors.remove(&id);
                    self.llms.insert(id, *active);
                    changed = true;
                }
                ConnectOutcome::Loading => {}
                ConnectOutcome::Failed(error) => {
                    self.llm_errors.insert(id, error);
                }
            }
        }
        changed
    }

    pub(super) fn rebuild_or_mark_pipeline_dirty(&mut self) {
        let Some(current) = &self.current else {
            self.llm_pipeline_dirty = false;
            return;
        };
        if current.pipeline.state() != DictationState::Idle {
            self.llm_pipeline_dirty = true;
            return;
        }
        let engine = Arc::clone(&current.engine);
        match self.rebuild_pipeline(engine) {
            Ok(pipeline) => {
                if let Some(current) = self.current.as_mut() {
                    current.pipeline = pipeline;
                }
                self.llm_pipeline_dirty = false;
            }
            Err(error) => self.emit(RuntimeEvent::Failed(error)),
        }
    }

    pub(super) fn sync_pipeline_llm_if_dirty(&mut self) {
        if self.llm_pipeline_dirty {
            self.rebuild_or_mark_pipeline_dirty();
        }
    }

    /// Installs the outcome of a background local LLM load back on the worker thread, discarding
    /// stale completions from models that were deselected or unloaded while loading.
    pub(super) fn finish_llm_load(&mut self, outcome: LlmLoadedOutcome) {
        let LlmLoadedOutcome {
            model_id,
            generation,
            descriptor,
            downloadable_local,
            result,
        } = outcome;
        let is_current = self
            .pending_llms
            .get(&model_id)
            .is_some_and(|pending| pending.generation == generation);
        if !is_current {
            if let Ok(connected) = result {
                connected.engine.interrupt();
                if let Some(subprocess) = connected.subprocess {
                    subprocess.close();
                }
            }
            return;
        }
        self.pending_llms.remove(&model_id);
        match result {
            Ok(connected) => {
                self.llm_errors.remove(&model_id);
                if let Some(old) = self.llms.insert(
                    model_id,
                    ActiveLlm {
                        runs_in_cloud: false,
                        downloadable_local,
                        descriptor: Some(descriptor),
                        engine: connected.engine,
                        subprocess: connected.subprocess,
                    },
                ) {
                    old.stop_subprocess();
                }
                self.rebuild_or_mark_pipeline_dirty();
            }
            Err(error) => {
                log::warn!(
                    target: "runtime",
                    "Language model {model_id} is unavailable ({:?}): {}",
                    error.kind,
                    error.detail.as_deref().unwrap_or("no detail")
                );
                self.llm_errors.insert(model_id, error);
            }
        }
    }

    /// Re-attempts connecting `model_id` once (for example when a shortcut is pressed after a
    /// previous connection failed or credentials were updated). Cloud models connect
    /// synchronously; local subprocess models load off the worker thread so shortcuts stay
    /// responsive.
    pub(super) fn reconnect_llm(&mut self, model_id: &ModelId) -> ReconnectOutcome {
        if self.pending_llms.contains_key(model_id) {
            return ReconnectOutcome::AlreadyLoading;
        }
        let previous_error = self.llm_errors.get(model_id).cloned();
        let custom_llms = self
            .setup
            .as_ref()
            .map(|setup| setup.custom_llms.clone())
            .unwrap_or_default();
        match self.connect_or_start_llm(&custom_llms, model_id) {
            ConnectOutcome::Connected(active) => {
                self.llm_errors.remove(model_id);
                self.llms.insert(model_id.clone(), *active);
                self.rebuild_or_mark_pipeline_dirty();
                ReconnectOutcome::Connected
            }
            ConnectOutcome::Loading => ReconnectOutcome::Loading { previous_error },
            ConnectOutcome::Failed(error) => {
                self.llm_errors.insert(model_id.clone(), error.clone());
                ReconnectOutcome::Failed(error)
            }
        }
    }

    /// Retries a previously failed post-recognition correction language model on dictation start.
    /// Models disconnected explicitly by [`Self::unload_llm`] have no error entry and stay off.
    pub(super) fn try_reconnect_failed_correction_llm(&mut self) {
        let model_id = match &self.setup {
            Some(setup) if setup.correction_prompt.is_some() => setup.settings.llm_model_id.clone(),
            _ => None,
        };
        let Some(model_id) = model_id else {
            return;
        };
        if self.llms.contains_key(&model_id)
            || self.pending_llms.contains_key(&model_id)
            || self.unloaded_llms.contains(&model_id)
            || !self.llm_errors.contains_key(&model_id)
            || !self.model_supports_capability(&model_id, LlmCapability::Correct)
        {
            return;
        }
        let _ = self.reconnect_llm(&model_id);
    }

    /// Stops and disconnects a loaded or loading language model so its weight files can be safely
    /// removed from disk on every platform.
    pub(super) fn unload_llm(&mut self, model_id: &ModelId) {
        self.unloaded_llms.insert(model_id.clone());
        self.llm_errors.remove(model_id);
        if let Some(pending) = self.pending_llms.remove(model_id) {
            pending.cancel_and_wait(Duration::from_millis(self.deps.config.llm_unload_poll_ms));
        }
        let Some(active) = self.llms.remove(model_id) else {
            return;
        };
        active.stop_subprocess();
        log::info!(target: "runtime", "Unloaded language model '{model_id}'");
        self.rebuild_or_mark_pipeline_dirty();
    }

    pub(super) fn pipeline_llm(&self) -> Option<Arc<dyn LlmEngine>> {
        match self.llms.len() {
            0 => None,
            1 => self
                .llms
                .values()
                .next()
                .map(|active| Arc::clone(&active.engine)),
            _ => {
                let engines = self
                    .llms
                    .iter()
                    .map(|(id, active)| (id.clone(), Arc::clone(&active.engine)))
                    .collect();
                Some(Arc::new(RoutedLlmEngine::new(engines)))
            }
        }
    }

    fn start_local_llm_load(
        &mut self,
        model_id: ModelId,
        descriptor: ModelDescriptor,
        subprocess: LocalSubprocess,
    ) {
        self.next_llm_generation = self.next_llm_generation.saturating_add(1);
        let pending = PendingLlm::spawn(
            model_id.clone(),
            self.next_llm_generation,
            descriptor,
            subprocess,
            self.commands.clone(),
        );
        if let Some(previous) = self.pending_llms.insert(model_id, pending) {
            previous.cancel();
        }
    }

    fn connect_or_start_llm(
        &mut self,
        custom_llms: &[ModelDescriptor],
        model_id: &ModelId,
    ) -> ConnectOutcome {
        #[cfg(test)]
        if let Some(resolver) = &self.overrides.llm_resolver {
            if let Some(engine) = resolver(model_id) {
                return ConnectOutcome::Connected(Box::new(ActiveLlm {
                    runs_in_cloud: false,
                    downloadable_local: false,
                    descriptor: None,
                    engine,
                    subprocess: None,
                }));
            }
            if let Some(descriptor) = self.lookup_llm_in(custom_llms, model_id)
                && descriptor.runs_in_cloud
                && let crate::LlmAvailability::Unavailable {
                    kind: LlmUnavailableKind::SecretMissing,
                    detail,
                } = crate::llm::check_llm_model(
                    descriptor,
                    &self.deps.llm_helpers,
                    &self.deps.llm_config,
                    Some(&self.deps.models),
                    self.deps.secrets.as_ref(),
                )
            {
                return ConnectOutcome::Failed(LlmConnectError {
                    kind: LlmUnavailableKind::SecretMissing,
                    detail,
                });
            }
            return ConnectOutcome::Failed(LlmConnectError {
                kind: LlmUnavailableKind::Other,
                detail: None,
            });
        }
        let Some(descriptor) = self.lookup_llm_in(custom_llms, model_id).cloned() else {
            let detail = format!("language model {model_id} is not in the catalog");
            log::warn!(target: "runtime", "{detail}; skipping connection");
            return ConnectOutcome::Failed(LlmConnectError {
                kind: LlmUnavailableKind::Other,
                detail: Some(detail),
            });
        };
        match crate::llm::prepare_llm_model(
            &descriptor,
            &self.deps.llm_helpers,
            &self.deps.llm_config,
            Some(&self.deps.models),
            self.deps.secrets.as_ref(),
            &self.deps.cloud_llm_config,
        ) {
            Ok(PreparedLlm::Ready(connected)) => ConnectOutcome::Connected(Box::new(ActiveLlm {
                runs_in_cloud: descriptor.runs_in_cloud,
                downloadable_local: !descriptor.provided_by_system && !descriptor.runs_in_cloud,
                descriptor: Some(descriptor),
                engine: connected.engine,
                subprocess: connected.subprocess,
            })),
            Ok(PreparedLlm::LocalSubprocess(subprocess)) => {
                self.start_local_llm_load(model_id.clone(), descriptor, subprocess);
                ConnectOutcome::Loading
            }
            Err((kind, detail)) => {
                log::warn!(
                    target: "runtime",
                    "Language model {model_id} is unavailable ({kind:?}): {}",
                    detail.as_deref().unwrap_or("no detail")
                );
                ConnectOutcome::Failed(LlmConnectError { kind, detail })
            }
        }
    }
}
