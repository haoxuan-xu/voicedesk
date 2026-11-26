use std::sync::atomic::Ordering;
use std::sync::{Arc, PoisonError};

use dictation_api::{AsrEngine, AudioSource};
use dictation_types::AppResult;
use pipeline::{DictationPipeline, DictationState, PipelineDeps, PipelineEvent, SpeechSplitter};

use super::history::keep;
use super::trace::DictationTrace;
use super::{Command, RuntimeEvent, Worker};
use crate::voice_splitter::VoiceSplitter;

impl Worker {
    pub(super) fn splitter(
        &self,
        max_duration_secs: Option<u32>,
    ) -> AppResult<Arc<dyn SpeechSplitter>> {
        #[cfg(test)]
        if let Some(splitter) = &self.overrides.splitter {
            return Ok(Arc::clone(splitter));
        }
        Ok(Arc::new(VoiceSplitter::new(
            self.deps.audio_config.clone(),
            max_duration_secs,
            self.deps.config.cutting(),
        )?))
    }

    pub(super) fn rebuild_pipeline(
        &self,
        engine: Arc<dyn AsrEngine>,
    ) -> AppResult<DictationPipeline> {
        let caps = engine.capabilities();
        let splitter = self.splitter(caps.max_duration_secs)?;
        let llm = self.pipeline_llm();
        let mut pipeline = DictationPipeline::new(PipelineDeps {
            audio: Arc::clone(&self.audio) as Arc<dyn AudioSource>,
            splitter,
            engine,
            injector: Arc::clone(&self.deps.injector),
            llm,
        })
        .with_clock(Arc::clone(&self.clock));
        let listener = Arc::clone(&self.listener);
        let commands = self.commands.clone();
        let processing = Arc::clone(&self.processing);
        let history = self.deps.history.clone();
        let recordings_dir = self.deps.recordings_dir.clone();
        let recording_policy = Arc::clone(&self.recording_policy);
        let audio_encoding = self.deps.audio_config.encoding;
        let learning = self.deps.learning.clone();
        let learning_state = Arc::clone(&self.learning_state);
        let learning_config = self.deps.config.learning.clone();
        let injector = Arc::clone(&self.deps.injector);
        let clock = Arc::clone(&self.clock);
        let active_mode = Arc::clone(&self.active_mode);
        let sound = Arc::clone(&self.sound);
        let audio = Arc::clone(&self.audio);
        pipeline.set_listener(Arc::new(move |event: &PipelineEvent| {
            match event {
                PipelineEvent::Completed { outcome } => {
                    sound.on_dictation_completed();
                    let mode_id = active_mode
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .clone();
                    let policy = *recording_policy
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner);
                    let trace = DictationTrace::from_completed(outcome);
                    trace.log_completed(
                        clock.now_ms(),
                        mode_id.as_ref().map(|id| id.as_str()),
                        &outcome.transcript.timings,
                    );
                    let mut keep_ok = true;
                    let history_id = match &history {
                        Some(history) => match keep(
                            &**history,
                            &*clock,
                            &outcome.transcript,
                            mode_id,
                            true,
                            Some(&trace),
                            outcome.recorded_audio.as_deref(),
                            recordings_dir.as_deref(),
                            policy,
                            &audio_encoding,
                        ) {
                            Ok(id) => id,
                            Err(error) => {
                                keep_ok = false;
                                log::error!(
                                    target: "runtime",
                                    "Could not save completed dictation to history (kind={}): {error}",
                                    error.kind.code()
                                );
                                listener(&RuntimeEvent::Failed(error));
                                None
                            }
                        },
                        None => None,
                    };
                    if keep_ok {
                        audio.discard_staging();
                    }
                    if let Some(learning) = &learning {
                        let (enabled, terms) = {
                            let state = learning_state
                                .lock()
                                .unwrap_or_else(PoisonError::into_inner);
                            (state.enabled, state.terms.clone())
                        };
                        if enabled
                            && let Err(error) = crate::learning::observe_correction(
                                &**learning,
                                outcome,
                                injector.check_injection_warning(),
                                &terms,
                                &learning_config,
                                clock.now_ms(),
                                history_id,
                            )
                        {
                            log::error!(
                                target: "runtime",
                                "Could not record vocabulary learning observation (kind={}): {error}",
                                error.kind.code()
                            );
                            listener(&RuntimeEvent::Failed(error));
                        }
                    }
                }
                PipelineEvent::Failed {
                    error,
                    mode_id: event_mode,
                    text,
                    transcript,
                    recorded_audio,
                    ..
                } => {
                    sound.on_dictation_failed();
                    let mode_id = active_mode
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .clone()
                        .or_else(|| event_mode.clone());
                    let now_ms = clock.now_ms();
                    let mut keep_ok = true;
                    if let Some(transcript) = transcript {
                        let mut trace = DictationTrace::from_failed(transcript);
                        if text.is_none() && trace.primary_failure_kind.is_none() {
                            trace.primary_failure_kind = Some(error.kind.code().into_owned());
                        }
                        trace.log_failed(
                            now_ms,
                            mode_id.as_ref().map(|id| id.as_str()),
                            &transcript.timings,
                            error,
                        );
                        let policy = *recording_policy
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner);
                        if (text.is_some() || recorded_audio.is_some())
                            && let Some(history) = &history
                            && let Err(storage_error) = keep(
                                &**history,
                                &*clock,
                                transcript,
                                mode_id,
                                false,
                                Some(&trace),
                                recorded_audio.as_deref(),
                                recordings_dir.as_deref(),
                                policy,
                                &audio_encoding,
                            )
                        {
                            keep_ok = false;
                            log::error!(
                                target: "runtime",
                                "Could not save failed dictation to history (kind={}): {storage_error}",
                                storage_error.kind.code()
                            );
                            listener(&RuntimeEvent::Failed(storage_error));
                        }
                    } else {
                        log::error!(
                            target: "voicedeck::dictation",
                            "dictation failed at_ms={now_ms} mode={} error_kind={} error={error}",
                            mode_id.as_ref().map_or("dictation", |id| id.as_str()),
                            error.kind.code()
                        );
                    }
                    if keep_ok {
                        audio.discard_staging();
                    }
                }
                PipelineEvent::StateChanged { from, to, .. } => {
                    processing.store(*to == DictationState::Processing, Ordering::SeqCst);
                    if *from == DictationState::Recording && *to == DictationState::Processing {
                        sound.on_recording_stopped_for_processing();
                    }
                }
                PipelineEvent::Cancelled { .. } => {
                    audio.discard_staging();
                    sound.ensure_restored_after_cancel();
                }
                PipelineEvent::RecordingEnded { .. } => {
                    sound.on_recording_interrupted();
                    let _ = commands.send(Command::Finish);
                }
                _ => {}
            }
            listener(&RuntimeEvent::Dictation(event.clone()));
        }));
        *self.cancel.lock().unwrap_or_else(PoisonError::into_inner) =
            Some(pipeline.cancel_handle());
        Ok(pipeline)
    }
}
