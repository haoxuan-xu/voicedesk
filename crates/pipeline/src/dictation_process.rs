use std::sync::Arc;
use std::time::Instant;

use dictation_types::{
    AppError, AppResult, ErrorKind, ModeOutput, OutputTiming, Transcript, TranscriptId,
};

use super::{DictationPipeline, FailedContext};
use crate::clean::{clean, following};
use crate::incremental_llm::IncrementalLlm;
use crate::live::LiveStep;
use crate::mode;
use crate::recognizer::{Recognizer, insert};
use crate::recorder::Stopped;
use crate::text_chunks::{is_chunkable_mode, run_chunked_correction, run_chunked_mode};
use crate::trace::elapsed_ms;
use crate::{DictationOutcome, DictationRequest, PipelineEvent};

impl DictationPipeline {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn process(
        &self,
        id: TranscriptId,
        request: DictationRequest,
        preceding_char: Option<char>,
        recognizer: Arc<Recognizer>,
        incremental_llm: Option<IncrementalLlm>,
        rest: AppResult<Stopped>,
        failed_ctx: &mut FailedContext,
    ) -> AppResult<DictationOutcome> {
        let process_started = Instant::now();
        let recognizer = Arc::try_unwrap(recognizer)
            .map_err(|_| AppError::internal("the recording still holds the recogniser"))?;
        let stopped = match rest {
            Ok(stopped) => stopped,
            Err(error) => {
                self.cancel.cancel();
                let _ = recognizer.finish();
                if let Some(incremental) = incremental_llm {
                    let _ = incremental.finish();
                }
                return Err(error);
            }
        };
        let recorded_audio = stopped.recorded_audio.map(Arc::new);
        if !self.cancel.is_cancelled() {
            if let Some(incremental) = &incremental_llm {
                incremental.enter_processing();
            }
            recognizer.rest(stopped.rest);
        }
        let mut recognized = match recognizer.finish() {
            Ok(recognized) => recognized,
            Err(error) => {
                self.cancel.cancel();
                if let Some(incremental) = incremental_llm {
                    let _ = incremental.finish();
                }
                if recorded_audio.is_some() {
                    let mut transcript = Transcript::new(
                        id.clone(),
                        String::new(),
                        request.recognition.languages.clone(),
                    );
                    transcript.audio_duration_ms = stopped.duration_ms;
                    failed_ctx.transcript = Some(transcript);
                    failed_ctx.recorded_audio = recorded_audio;
                }
                return Err(error);
            }
        };
        if self.cancel.is_cancelled() {
            if let Some(incremental) = incremental_llm {
                let _ = incremental.finish();
            }
            recognized.live.clear_pending(&*self.deps.injector);
            return Err(AppError::cancelled("the dictation was cancelled"));
        }
        let partial_failure = recognized.failure.or(stopped.failure);
        let request = &request;
        let clean_started = Instant::now();
        let cleaned = clean(
            &recognized.segments,
            &request.recognition,
            request.fillers.as_ref(),
            request.chinese_script,
            &request.terms,
        );
        let clean_ms = elapsed_ms(clean_started);
        if cleaned.is_empty()
            && let Some(failure) = partial_failure
        {
            self.cancel.cancel();
            if let Some(incremental) = incremental_llm {
                let _ = incremental.finish();
            }
            recognized.live.clear_pending(&*self.deps.injector);
            if recorded_audio.is_some() {
                let mut transcript = Transcript::new(
                    id.clone(),
                    String::new(),
                    request.recognition.languages.clone(),
                );
                transcript.audio_duration_ms = stopped.duration_ms;
                recognized.trace.apply_to(
                    &mut transcript,
                    clean_ms,
                    None,
                    None,
                    elapsed_ms(process_started),
                );
                failed_ctx.transcript = Some(transcript);
                failed_ctx.recorded_audio = recorded_audio;
            }
            return Err(failure);
        }
        if let Some(failure) = &partial_failure {
            log::warn!(
                target: "pipeline",
                "Dictation {} kept recognised text despite partial failure (kind={}): {failure}",
                id,
                failure.kind.code()
            );
        }
        let already_inserted = !recognized.inserted.is_empty();
        let active_mode_id = request.mode.as_ref().map(|entry| entry.mode.id.clone());
        let display_only = request
            .mode
            .as_ref()
            .is_some_and(|entry| entry.mode.output == ModeOutput::DisplayOnly);
        let mut record_failed_llm = |error: &AppError, llm_elapsed: Option<u64>, set_raw: bool| {
            if error.kind == ErrorKind::Cancelled {
                return;
            }
            let mut transcript = text::transcript_from_segments(
                id.clone(),
                recognized.segments.clone(),
                request.recognition.languages.clone(),
            );
            if set_raw {
                transcript.raw_text = cleaned.clone();
            }
            transcript.final_text = Some(cleaned.clone());
            transcript.audio_duration_ms = stopped.duration_ms;
            recognized.trace.apply_to(
                &mut transcript,
                clean_ms,
                llm_elapsed,
                recognized.insert_ran.then_some(recognized.insert_ms),
                elapsed_ms(process_started),
            );
            failed_ctx.text = Some(cleaned.clone());
            failed_ctx.transcript = Some(transcript);
            failed_ctx.recorded_audio = recorded_audio.clone();
        };
        let (text, corrected, pre_correction_text, mode_applied, truncated, token_usage, llm_ms) =
            if let Some(incremental) = incremental_llm {
                let outcome = match incremental.finish() {
                    Ok(outcome) => outcome,
                    Err(error) => {
                        let mut transcript = text::transcript_from_segments(
                            id.clone(),
                            recognized.segments.clone(),
                            request.recognition.languages.clone(),
                        );
                        transcript.final_text = (!cleaned.is_empty()).then(|| cleaned.clone());
                        transcript.audio_duration_ms = stopped.duration_ms;
                        failed_ctx.text = (!cleaned.is_empty()).then_some(cleaned);
                        failed_ctx.transcript = Some(transcript);
                        failed_ctx.recorded_audio = recorded_audio;
                        return Err(error);
                    }
                };
                if let Some(error) = outcome.failure {
                    record_failed_llm(&error, outcome.llm_ms, false);
                    return Err(error);
                }
                let output_text = if cleaned.is_empty() {
                    String::new()
                } else {
                    outcome.text
                };
                let pre_correction_text = outcome.corrected.then_some(cleaned.clone());
                (
                    output_text,
                    outcome.corrected,
                    pre_correction_text,
                    outcome.mode_applied,
                    false,
                    outcome.token_usage,
                    outcome.llm_ms,
                )
            } else if let Some(mode_request) = &request.mode
                && mode_request.mode.llm.is_some()
            {
                if is_chunkable_mode(mode_request) && request.output == OutputTiming::AtTheEnd {
                    let token = self.cancel.token();
                    let llm_started = Instant::now();
                    match run_chunked_mode(
                        self.deps.llm.as_ref(),
                        &cleaned,
                        &recognized.segments,
                        mode_request,
                        &request.recognition,
                        &request.terms,
                        &token,
                        || {
                            self.emit(PipelineEvent::LlmProcessing {
                                id: id.clone(),
                                mode: Some(mode_request.mode.id.clone()),
                            });
                        },
                    ) {
                        Ok(result) => (
                            result.text,
                            false,
                            None,
                            result.applied,
                            false,
                            result.token_usage,
                            result.llm_ms,
                        ),
                        Err(error) => {
                            record_failed_llm(&error, Some(elapsed_ms(llm_started)), false);
                            return Err(error);
                        }
                    }
                } else {
                    if display_only && !cleaned.is_empty() {
                        self.emit(PipelineEvent::ModeInputReady {
                            id: id.clone(),
                            mode: mode_request.mode.id.clone(),
                            text: cleaned.clone(),
                        });
                    }
                    let on_delta = display_only.then(|| {
                        let listener = self.listener.clone();
                        let event_id = id.clone();
                        let event_mode = mode_request.mode.id.clone();
                        Box::new(move |delta: &str| {
                            if let Some(listener) = &listener {
                                listener(&PipelineEvent::ModeOutputDelta {
                                    id: event_id.clone(),
                                    mode: event_mode.clone(),
                                    delta: delta.to_owned(),
                                });
                            }
                        }) as crate::llm_call::DeltaCallback
                    });
                    let token = self.cancel.token();
                    let llm_started = Instant::now();
                    match mode::run(
                        self.deps.llm.as_ref(),
                        &cleaned,
                        &recognized.segments,
                        mode_request,
                        &request.recognition,
                        &request.terms,
                        request.output,
                        &token,
                        || {
                            self.emit(PipelineEvent::LlmProcessing {
                                id: id.clone(),
                                mode: Some(mode_request.mode.id.clone()),
                            });
                        },
                        on_delta,
                    ) {
                        Ok(result) => {
                            let llm_ms = result.applied.then(|| elapsed_ms(llm_started));
                            (
                                result.text,
                                false,
                                None,
                                result.applied,
                                result.truncated,
                                result.token_usage,
                                llm_ms,
                            )
                        }
                        Err(error) => {
                            record_failed_llm(&error, Some(elapsed_ms(llm_started)), display_only);
                            return Err(error);
                        }
                    }
                }
            } else {
                let skip_correction = already_inserted || request.output == OutputTiming::Live;
                if !skip_correction
                    && let (Some(llm), Some(correction)) = (&self.deps.llm, &request.correction)
                {
                    let token = self.cancel.token();
                    let result = run_chunked_correction(
                        llm,
                        &cleaned,
                        correction,
                        &request.terms,
                        &token,
                        || {
                            self.emit(PipelineEvent::LlmProcessing {
                                id: id.clone(),
                                mode: None,
                            });
                        },
                    );
                    let pre_correction_text = result.corrected.then_some(cleaned.clone());
                    (
                        result.text,
                        result.corrected,
                        pre_correction_text,
                        false,
                        false,
                        result.token_usage,
                        result.llm_ms,
                    )
                } else {
                    (cleaned.clone(), false, None, false, false, None, None)
                }
            };
        self.check_cancelled()?;
        let mut transcript = text::transcript_from_segments(
            id,
            recognized.segments.clone(),
            request.recognition.languages.clone(),
        );
        if display_only {
            transcript.raw_text = cleaned;
        }
        transcript.final_text = Some(text.clone());
        transcript.token_usage = token_usage;
        transcript.audio_duration_ms = stopped.duration_ms;

        let mut insert_ms = recognized.insert_ms;
        let mut insert_ran = recognized.insert_ran;
        let finish_outcome = |mut transcript: Transcript,
                              insert: Option<dictation_types::InsertOutcome>,
                              insert_ran: bool,
                              insert_ms: u64| {
            recognized.trace.apply_to(
                &mut transcript,
                clean_ms,
                llm_ms,
                insert_ran.then_some(insert_ms),
                elapsed_ms(process_started),
            );
            DictationOutcome {
                transcript,
                insert,
                mode_id: active_mode_id.clone(),
                corrected,
                pre_correction_text: pre_correction_text.clone(),
                mode_applied,
                truncated,
                recorded_audio: recorded_audio.clone(),
            }
        };

        if display_only {
            return Ok(finish_outcome(transcript, None, insert_ran, insert_ms));
        }

        if recognized.live.is_active() {
            let synced = if text != recognized.inserted || recognized.live.has_pending() {
                let remaining = match text.strip_prefix(&recognized.inserted) {
                    Some(suffix) => suffix.to_owned(),
                    None => {
                        let left = &recognized.segments[recognized.inserted_segments..];
                        let left = clean(
                            left,
                            &request.recognition,
                            request.fillers.as_ref(),
                            request.chinese_script,
                            &request.terms,
                        );
                        following(&recognized.inserted, &left).1
                    }
                };
                let live_started = Instant::now();
                match recognized.live.update(&*self.deps.injector, &remaining, "") {
                    LiveStep::Updated(outcome) => {
                        insert_ms = insert_ms.saturating_add(elapsed_ms(live_started));
                        insert_ran = true;
                        recognized.insert = Some(outcome);
                        true
                    }
                    LiveStep::Unchanged => true,
                    LiveStep::FellBack(residual) => {
                        insert_ms = insert_ms.saturating_add(elapsed_ms(live_started));
                        insert_ran = true;
                        recognized.inserted.push_str(&residual);
                        false
                    }
                    LiveStep::Inactive => false,
                }
            } else {
                true
            };
            if synced {
                return Ok(finish_outcome(
                    transcript,
                    (!text.is_empty()).then_some(recognized.insert).flatten(),
                    insert_ran,
                    insert_ms,
                ));
            }
        }

        let rest = if !recognized.inserted.is_empty() {
            match text.strip_prefix(&recognized.inserted) {
                Some(suffix) => suffix.to_owned(),
                None => {
                    let left = &recognized.segments[recognized.inserted_segments..];
                    let left = clean(
                        left,
                        &request.recognition,
                        request.fillers.as_ref(),
                        request.chinese_script,
                        &request.terms,
                    );
                    following(&recognized.inserted, &left).1
                }
            }
        } else {
            text.clone()
        };
        if rest.is_empty() {
            return Ok(finish_outcome(
                transcript,
                (!text.is_empty()).then_some(recognized.insert).flatten(),
                insert_ran,
                insert_ms,
            ));
        }
        self.check_cancelled()?;
        let leading_space = recognized.inserted.is_empty()
            && preceding_char.is_some_and(|prev| text::needs_leading_space(prev, &rest));
        let final_insert_started = Instant::now();
        insert_ran = true;
        let insert = match insert(&self.inserting(request), &rest, leading_space) {
            Ok(outcome) => {
                insert_ms = insert_ms.saturating_add(elapsed_ms(final_insert_started));
                outcome
            }
            Err(error) => {
                insert_ms = insert_ms.saturating_add(elapsed_ms(final_insert_started));
                recognized.trace.apply_to(
                    &mut transcript,
                    clean_ms,
                    llm_ms,
                    Some(insert_ms),
                    elapsed_ms(process_started),
                );
                failed_ctx.text = Some(rest);
                failed_ctx.transcript = Some(transcript);
                failed_ctx.recorded_audio = recorded_audio;
                return Err(error);
            }
        };
        Ok(finish_outcome(
            transcript,
            Some(insert),
            insert_ran,
            insert_ms,
        ))
    }
}
