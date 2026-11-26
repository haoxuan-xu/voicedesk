use dictation_types::{
    AppError, AppResult, AsrOptions, InsertMethod, LlmCapability, ModeId, ModeOutput, OutputTiming,
    PromptVariable, RecordingSource, TermSource,
};
use pipeline::{CorrectionRequest, DictationRequest, ModeRequest};

use super::llm_setup::ReconnectOutcome;
use super::selected_audio::capture_config;
use super::{ModeNotReadyReason, RuntimeEvent, Worker};
use crate::LlmUnavailableKind;

impl Worker {
    /// Verifies that a shortcut-bound mode has every required piece of configuration and a
    /// connected language model before recording begins, retrying connection once when absent.
    pub(super) fn ensure_mode_ready(&mut self, mode_id: &ModeId) -> Option<RuntimeEvent> {
        let Some(setup) = &self.setup else {
            return Some(RuntimeEvent::StartFailed(AppError::validation(
                "dictation is not set up yet",
            )));
        };
        let Some(mode_setup) = setup.modes.iter().find(|entry| &entry.mode.id == mode_id) else {
            return Some(RuntimeEvent::StartFailed(AppError::not_found(format!(
                "mode '{mode_id}' is not configured"
            ))));
        };
        if mode_setup.mode.uses(PromptVariable::TargetLanguage)
            && mode_setup.mode.target_language.is_none()
        {
            return Some(RuntimeEvent::ModeNotReady {
                mode: mode_id.clone(),
                reason: ModeNotReadyReason::TargetLanguageMissing,
                unavailable: None,
                detail: None,
            });
        }
        if mode_setup.mode.llm.is_some() {
            let Some(model_id) = mode_setup.llm_model_id.clone() else {
                return Some(RuntimeEvent::ModeNotReady {
                    mode: mode_id.clone(),
                    reason: ModeNotReadyReason::LlmModelMissing,
                    unavailable: None,
                    detail: None,
                });
            };
            let required = mode_setup.required_capability.or_else(|| {
                mode_setup
                    .mode
                    .uses(PromptVariable::TargetLanguage)
                    .then_some(LlmCapability::Translate)
            });
            if let Some(required) = required
                && !self.model_supports_capability(&model_id, required)
            {
                return Some(RuntimeEvent::ModeNotReady {
                    mode: mode_id.clone(),
                    reason: ModeNotReadyReason::LlmModelUnavailable,
                    unavailable: None,
                    detail: None,
                });
            }
            if !self.llms.contains_key(&model_id) {
                if self.unloaded_llms.contains(&model_id) {
                    return Some(RuntimeEvent::ModeNotReady {
                        mode: mode_id.clone(),
                        reason: ModeNotReadyReason::LlmModelUnavailable,
                        unavailable: Some(LlmUnavailableKind::ModelNotReady),
                        detail: Some(format!("language model {model_id} was unloaded")),
                    });
                }
                match self.reconnect_llm(&model_id) {
                    ReconnectOutcome::Connected => {}
                    ReconnectOutcome::AlreadyLoading => {
                        return Some(RuntimeEvent::ModeNotReady {
                            mode: mode_id.clone(),
                            reason: ModeNotReadyReason::LlmModelUnavailable,
                            unavailable: Some(LlmUnavailableKind::ModelNotReady),
                            detail: Some(format!("language model {model_id} is still loading")),
                        });
                    }
                    ReconnectOutcome::Loading { previous_error } => {
                        let (unavailable, detail) = match previous_error {
                            Some(error) => (Some(error.kind), error.detail),
                            None => (
                                Some(LlmUnavailableKind::ModelNotReady),
                                Some(format!("language model {model_id} is loading")),
                            ),
                        };
                        return Some(RuntimeEvent::ModeNotReady {
                            mode: mode_id.clone(),
                            reason: ModeNotReadyReason::LlmModelUnavailable,
                            unavailable,
                            detail,
                        });
                    }
                    ReconnectOutcome::Failed(error) => {
                        if error.kind == LlmUnavailableKind::SecretMissing {
                            return Some(RuntimeEvent::StartFailed(AppError::secret_missing(
                                error.detail.unwrap_or_else(|| {
                                    format!(
                                        "missing API credential for cloud language model {model_id}"
                                    )
                                }),
                            )));
                        }
                        return Some(RuntimeEvent::ModeNotReady {
                            mode: mode_id.clone(),
                            reason: ModeNotReadyReason::LlmModelUnavailable,
                            unavailable: Some(error.kind),
                            detail: error.detail,
                        });
                    }
                }
            }
        }
        None
    }

    pub(super) fn request(
        &self,
        mode_id: Option<&ModeId>,
    ) -> AppResult<(RecordingSource, DictationRequest)> {
        self.build_request(mode_id, false)
    }

    /// Builds a dictation request for offline re-transcription of a saved recording without
    /// requiring live capture (`recording_source`), cursor insertion (`insert_method`), or
    /// `output_timing` settings, and falling back to plain dictation if an older entry's custom
    /// mode was deleted.
    pub(super) fn request_for_retranscribe(
        &self,
        mode_id: Option<&ModeId>,
    ) -> AppResult<DictationRequest> {
        self.build_request(mode_id, true).map(|(_, req)| req)
    }

    fn build_request(
        &self,
        mode_id: Option<&ModeId>,
        offline: bool,
    ) -> AppResult<(RecordingSource, DictationRequest)> {
        let (Some(setup), Some(current)) = (&self.setup, &self.current) else {
            return Err(AppError::validation("dictation is not set up yet"));
        };
        let settings = &setup.settings;
        let mode_setup = match mode_id {
            Some(id) => match setup.modes.iter().find(|entry| &entry.mode.id == id) {
                Some(found) => Some(found),
                None if offline => None,
                None => {
                    return Err(AppError::not_found(format!(
                        "mode '{id}' is not configured"
                    )));
                }
            },
            None => None,
        };
        let primary = &current.models[0];
        let caps = current.engine.capabilities();
        let supported_languages =
            crate::asr_fallback::filter_supported_languages(&caps, &settings.languages)
                .ok_or_else(|| {
                    AppError::unsupported_language(format!(
                        "model {primary} does not support any of {}",
                        settings.languages
                    ))
                })?;
        if let Some(restriction) = caps
            .check_languages(&supported_languages)
            .into_iter()
            .next()
        {
            return Err(AppError::new(
                restriction.error_kind(),
                format!("model {primary} cannot recognise {supported_languages}: {restriction:?}"),
            ));
        }
        if let Some(descriptor) = self.lookup_asr(primary, &current.cloud_descriptors)
            && !descriptor.runs_in_cloud
        {
            asr_local::check_locale_variants(descriptor, &supported_languages)?;
        }
        let source = if offline {
            settings
                .recording_source
                .unwrap_or(RecordingSource::Microphone)
        } else {
            settings
                .recording_source
                .ok_or_else(|| AppError::validation("no recording source has been chosen"))?
        };
        let display_only =
            mode_setup.is_some_and(|entry| entry.mode.output == ModeOutput::DisplayOnly);
        let insert_method = if display_only || offline {
            settings.insert_method.unwrap_or(InsertMethod::CopyOnly)
        } else {
            mode_setup
                .and_then(|entry| entry.mode.insert_method)
                .or(settings.insert_method)
                .ok_or_else(|| AppError::validation("no way to insert text has been chosen"))?
        };
        let capture = capture_config(
            source,
            settings,
            current.sample_rate_hz,
            self.deps.config.capture_chunk_ms,
        );
        let mut recognition = AsrOptions::new(settings.languages.clone());
        recognition.streaming = caps.supports_streaming;
        recognition.model_id = (current.active_models.len() == 1).then(|| primary.clone());
        if caps.supports_hotwords {
            recognition.hotwords = setup
                .terms
                .iter()
                .filter(|term| term.source == TermSource::Manual)
                .cloned()
                .collect();
        } else if setup
            .terms
            .iter()
            .any(|term| term.source == TermSource::Manual)
        {
            let manual_count = setup
                .terms
                .iter()
                .filter(|term| term.source == TermSource::Manual)
                .count();
            log::info!(
                target: "runtime",
                "Model {primary} does not support hotwords; omitting {manual_count} manual dictionary term(s) from ASR request"
            );
        }
        let runs_llm_mode = mode_setup.is_some_and(|entry| entry.mode.llm.is_some());
        let output = if runs_llm_mode || offline {
            OutputTiming::AtTheEnd
        } else {
            settings
                .output_timing
                .ok_or_else(|| AppError::validation("no way to output text has been chosen"))?
        };
        let keep_audio = self.deps.history.is_some()
            && self.deps.recordings_dir.is_some()
            && settings.history_enabled
            && settings.audio_retention_days != Some(0)
            && settings.audio_format.is_some();
        let correction = if runs_llm_mode {
            None
        } else {
            match (&settings.llm_model_id, &setup.correction_prompt) {
                (Some(model_id), Some(prompt))
                    if self.llms.contains_key(model_id)
                        && self.model_supports_capability(model_id, LlmCapability::Correct) =>
                {
                    Some(CorrectionRequest {
                        prompt: prompt.clone(),
                        dictionary_template: setup.correction_dictionary_template.clone(),
                        model_id: Some(model_id.clone()),
                        tuning: self.deps.pipeline_config.correction.clone(),
                    })
                }
                _ => None,
            }
        };
        let mode = mode_setup.map(|entry| {
            let target_language_label = entry
                .mode
                .target_language
                .as_ref()
                .zip(entry.llm_model_id.as_ref())
                .and_then(|(target, model_id)| self.lookup_llm(model_id).map(|d| (d, target)))
                .and_then(|(descriptor, target)| {
                    llm_local::format_target_language_for_model(descriptor, target)
                });
            ModeRequest {
                mode: entry.mode.clone(),
                dictionary_template: entry.dictionary_template.clone(),
                target_language_label,
                model_id: entry.llm_model_id.clone(),
                tuning: self.deps.pipeline_config.mode.clone(),
            }
        });
        Ok((
            source,
            DictationRequest {
                capture,
                recognition,
                insert_method,
                output,
                pause_check_ms: self.deps.config.pause_check_ms,
                partial: self.deps.pipeline_config.partial.clone(),
                continuation: self.deps.pipeline_config.continuation.clone(),
                fillers: setup.fillers.clone(),
                chinese_script: settings.chinese_script,
                terms: setup.terms.clone(),
                correction,
                mode,
                keep_audio,
            },
        ))
    }
}

#[cfg(test)]
#[path = "request_tests.rs"]
mod tests;
