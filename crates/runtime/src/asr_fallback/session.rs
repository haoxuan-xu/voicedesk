use std::sync::Arc;

use dictation_api::AsrSession;
use dictation_types::{AppError, AppResult, AsrOptions, ErrorKind, RequestRoute, Transcript};

use super::{
    CandidateRun, EngineEntry, OpGuard, STAGE_ASR_FALLBACK, Shared, attach_routes,
    interrupted_error, interrupted_or, route_for_entry, should_fallback,
};

pub(crate) struct FallbackSession {
    shared: Arc<Shared>,
    opts: AsrOptions,
    candidates: Vec<usize>,
    position: usize,
    current: Option<Box<dyn AsrSession>>,
    /// Samples accepted so far, replayed on the next engine if the current one fails with a
    /// retryable error.
    buffered: Vec<f32>,
    failed_routes: Vec<RequestRoute>,
    primary_failure_kind: Option<ErrorKind>,
    op: Option<OpGuard>,
    ended: bool,
}

impl FallbackSession {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        shared: Arc<Shared>,
        opts: AsrOptions,
        candidates: Vec<usize>,
        position: usize,
        session: Box<dyn AsrSession>,
        failed_routes: Vec<RequestRoute>,
        primary_failure_kind: Option<ErrorKind>,
        op: OpGuard,
    ) -> Self {
        Self {
            shared,
            opts,
            candidates,
            position,
            current: Some(session),
            buffered: Vec::new(),
            failed_routes,
            primary_failure_kind,
            op: Some(op),
            ended: false,
        }
    }

    fn ensure_open(&self) -> AppResult<()> {
        if self.ended {
            return Err(AppError::asr("the recognition session has already ended"));
        }
        Ok(())
    }

    fn is_interrupted(&self) -> bool {
        self.op.as_ref().is_some_and(OpGuard::is_interrupted)
    }

    fn current_engine_idx(&self) -> usize {
        self.candidates[self.position]
    }

    fn current_entry(&self) -> &EngineEntry {
        &self.shared.engines[self.current_engine_idx()]
    }

    fn resolved_primary_failure_kind(&self) -> Option<ErrorKind> {
        self.primary_failure_kind
            .clone()
            .or_else(|| self.shared.last_failure_kind(0))
    }

    fn fail_current(&mut self, err: &AppError) {
        if let Some(mut session) = self.current.take() {
            let _ = session.cancel();
        }
        let failed_idx = self.current_engine_idx();
        self.shared.log_failure(failed_idx, err, true);
        if failed_idx == 0 && self.primary_failure_kind.is_none() {
            self.primary_failure_kind = Some(err.kind.clone());
        }
        let entry = &self.shared.engines[failed_idx];
        self.failed_routes.push(route_for_entry(
            STAGE_ASR_FALLBACK,
            entry,
            entry.model_id.clone(),
        ));
    }

    fn terminate(&mut self) {
        self.ended = true;
        self.current = None;
        self.buffered.clear();
        self.op = None;
    }

    fn cancel_and_terminate(&mut self) {
        if let Some(mut session) = self.current.take() {
            let _ = session.cancel();
        }
        self.terminate();
    }
}

impl AsrSession for FallbackSession {
    fn push_audio(&mut self, samples: &[f32]) -> AppResult<Option<Transcript>> {
        self.ensure_open()?;
        if self.is_interrupted() {
            self.cancel_and_terminate();
            return Err(interrupted_error());
        }

        let outcome = match self.current.as_mut() {
            Some(session) => session.push_audio(samples),
            None => return Err(AppError::asr("the recognition session has already ended")),
        };

        match outcome {
            Ok(partial) => {
                if self.is_interrupted() {
                    self.cancel_and_terminate();
                    return Err(interrupted_error());
                }
                self.buffered.extend_from_slice(samples);
                let used_fallback = self.current_engine_idx() != 0;
                let primary_failure = self.resolved_primary_failure_kind();
                Ok(partial.map(|mut transcript| {
                    attach_routes(
                        &mut transcript,
                        &self.failed_routes,
                        self.current_entry(),
                        self.opts.model_id.clone(),
                        used_fallback,
                        primary_failure.clone(),
                    );
                    transcript
                }))
            }
            Err(err) => {
                if self.is_interrupted() {
                    self.cancel_and_terminate();
                    return Err(interrupted_or(err));
                }
                if !should_fallback(&err) {
                    self.shared
                        .log_failure(self.candidates[self.position], &err, false);
                    return Err(err);
                }

                self.fail_current(&err);
                self.buffered.extend_from_slice(samples);

                let Some(op) = self.op.as_ref() else {
                    self.terminate();
                    return Err(interrupted_error());
                };
                let result = self.shared.try_candidates(
                    CandidateRun {
                        candidates: &self.candidates,
                        start_pos: self.position + 1,
                        op,
                        failed_routes: &mut self.failed_routes,
                        primary_failure_kind: &mut self.primary_failure_kind,
                        last_error: Some(err),
                    },
                    &self.opts,
                    |entry, adapted| replay_push(entry, adapted, &self.buffered),
                    |(mut session, _)| {
                        let _ = session.cancel();
                    },
                );
                match result {
                    Ok((next_pos, (next_session, partial))) => {
                        self.position = next_pos;
                        self.current = Some(next_session);
                        let used_fallback = self.current_engine_idx() != 0;
                        let primary_failure = self.resolved_primary_failure_kind();
                        Ok(partial.map(|mut transcript| {
                            attach_routes(
                                &mut transcript,
                                &self.failed_routes,
                                self.current_entry(),
                                self.opts.model_id.clone(),
                                used_fallback,
                                primary_failure.clone(),
                            );
                            transcript
                        }))
                    }
                    Err(err) => {
                        self.terminate();
                        Err(err)
                    }
                }
            }
        }
    }

    fn partial_transcript(&self) -> AppResult<Option<Transcript>> {
        if self.is_interrupted() {
            return Err(interrupted_error());
        }
        if self.ended {
            return Ok(None);
        }
        let Some(session) = self.current.as_ref() else {
            return Ok(None);
        };
        let used_fallback = self.current_engine_idx() != 0;
        let primary_failure = self.resolved_primary_failure_kind();
        Ok(session.partial_transcript()?.map(|mut transcript| {
            attach_routes(
                &mut transcript,
                &self.failed_routes,
                self.current_entry(),
                self.opts.model_id.clone(),
                used_fallback,
                primary_failure.clone(),
            );
            transcript
        }))
    }

    fn finish(&mut self) -> AppResult<Transcript> {
        self.ensure_open()?;
        if self.is_interrupted() {
            self.cancel_and_terminate();
            return Err(interrupted_error());
        }

        let outcome = match self.current.as_mut() {
            Some(session) => session.finish(),
            None => return Err(AppError::asr("the recognition session has already ended")),
        };

        let (winner_idx, mut transcript) = match outcome {
            Ok(transcript) => {
                if self.is_interrupted() {
                    self.terminate();
                    return Err(interrupted_error());
                }
                (self.current_engine_idx(), transcript)
            }
            Err(err) => {
                if self.is_interrupted() {
                    self.cancel_and_terminate();
                    return Err(interrupted_or(err));
                }
                if !should_fallback(&err) {
                    self.shared
                        .log_failure(self.candidates[self.position], &err, false);
                    self.terminate();
                    return Err(err);
                }

                self.fail_current(&err);
                let Some(op) = self.op.as_ref() else {
                    self.terminate();
                    return Err(interrupted_error());
                };
                let result = self.shared.try_candidates(
                    CandidateRun {
                        candidates: &self.candidates,
                        start_pos: self.position + 1,
                        op,
                        failed_routes: &mut self.failed_routes,
                        primary_failure_kind: &mut self.primary_failure_kind,
                        last_error: Some(err),
                    },
                    &self.opts,
                    |entry, adapted| replay_and_finish(entry, adapted, &self.buffered),
                    |_| {},
                );
                match result {
                    Ok((next_pos, transcript)) => (self.candidates[next_pos], transcript),
                    Err(err) => {
                        self.terminate();
                        return Err(err);
                    }
                }
            }
        };

        self.shared.record_success(winner_idx);
        let primary_failure = self.resolved_primary_failure_kind();
        attach_routes(
            &mut transcript,
            &self.failed_routes,
            &self.shared.engines[winner_idx],
            self.opts.model_id.clone(),
            winner_idx != 0,
            primary_failure,
        );
        self.terminate();
        Ok(transcript)
    }

    fn cancel(&mut self) -> AppResult<()> {
        if self.ended {
            return Ok(());
        }
        self.ended = true;
        self.buffered.clear();
        self.op = None;
        if let Some(mut session) = self.current.take() {
            session.cancel()
        } else {
            Ok(())
        }
    }
}

fn replay_push(
    entry: &EngineEntry,
    opts: AsrOptions,
    buffered: &[f32],
) -> AppResult<(Box<dyn AsrSession>, Option<Transcript>)> {
    let mut session = entry.engine.start(opts)?;
    match session.push_audio(buffered) {
        Ok(partial) => Ok((session, partial)),
        Err(err) => {
            let _ = session.cancel();
            Err(err)
        }
    }
}

fn replay_and_finish(
    entry: &EngineEntry,
    opts: AsrOptions,
    buffered: &[f32],
) -> AppResult<Transcript> {
    let mut session = entry.engine.start(opts)?;
    if !buffered.is_empty()
        && let Err(err) = session.push_audio(buffered)
    {
        let _ = session.cancel();
        return Err(err);
    }
    match session.finish() {
        Ok(transcript) => Ok(transcript),
        Err(err) => {
            let _ = session.cancel();
            Err(err)
        }
    }
}
