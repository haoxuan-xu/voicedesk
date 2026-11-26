use std::sync::Arc;

use dictation_api::AsrSession;
use dictation_types::{
    AppError, AppResult, AsrOptions, ErrorKind, StageTimings, Transcript, TranscriptId,
    TranscriptSegment,
};

use crate::backend::{PartialSpeech, StreamingSpeechSession};
use crate::engine::{InUse, Inner, Running, STAGE_MODEL_LOAD, STAGE_RECOGNITION, cancelled};

pub(crate) struct BufferedSession {
    engine: Arc<Inner>,
    opts: AsrOptions,
    samples: Vec<f32>,
    ended: bool,
}

impl BufferedSession {
    pub(crate) fn new(engine: Arc<Inner>, opts: AsrOptions) -> Self {
        Self {
            engine,
            opts,
            samples: Vec::new(),
            ended: false,
        }
    }

    fn ensure_open(&self) -> AppResult<()> {
        if self.ended {
            return Err(AppError::asr("the recognition session has already ended"));
        }
        Ok(())
    }
}

impl AsrSession for BufferedSession {
    fn push_audio(&mut self, samples: &[f32]) -> AppResult<Option<Transcript>> {
        self.ensure_open()?;
        self.engine
            .check_length(self.samples.len().saturating_add(samples.len()))?;
        self.samples.extend_from_slice(samples);
        Ok(None)
    }

    /// On failure the session keeps its audio and stays open, so finishing can be retried.
    fn finish(&mut self) -> AppResult<Transcript> {
        self.ensure_open()?;
        let transcript = self.engine.recognise(&self.samples, &self.opts)?;
        self.ended = true;
        self.samples = Vec::new();
        Ok(transcript)
    }

    fn cancel(&mut self) -> AppResult<()> {
        self.ended = true;
        self.samples = Vec::new();
        Ok(())
    }
}

/// Live local session bridging a backend [`StreamingSpeechSession`] into [`AsrSession`].
pub(crate) struct StreamingSession {
    engine: Arc<Inner>,
    opts: AsrOptions,
    transcript_id: TranscriptId,
    load_ms: Option<u64>,
    started_monotonic_ms: u64,
    samples_pushed: usize,
    session: Option<Box<dyn StreamingSpeechSession>>,
    held: Option<InUse>,
    running: Option<Running>,
    ended: bool,
}

impl StreamingSession {
    pub(crate) fn open(engine: Arc<Inner>, opts: AsrOptions) -> AppResult<Self> {
        let transcript_id = engine.next_transcript_id();
        let running = engine.start_running();
        let mut load_ms = None;
        let mut tried = false;

        let (held, session, started_monotonic_ms) = loop {
            let (held, loaded) = engine.hold_model(&running.token)?;
            if let Some(ms) = loaded {
                load_ms = Some(ms);
            }
            let started = engine.monotonic_ms();
            let outcome = held.model.start_session(
                engine.caps.sample_rate_hz,
                &opts,
                engine.partial_min_interval_ms(),
                &running.token,
            );
            match outcome {
                Ok(session) => break (held, session, started),
                Err(err) => {
                    let model = Arc::clone(&held.model);
                    drop(held);
                    engine.discard_if_unusable(&model);
                    if err.kind != ErrorKind::Timeout
                        && !tried
                        && !model.is_usable()
                        && model.stopped_by_cancel()
                        && !running.token.is_cancelled()
                    {
                        tried = true;
                        continue;
                    }
                    return Err(err);
                }
            }
        };

        Ok(Self {
            engine,
            opts,
            transcript_id,
            load_ms,
            started_monotonic_ms,
            samples_pushed: 0,
            session: Some(session),
            held: Some(held),
            running: Some(running),
            ended: false,
        })
    }

    fn is_cancelled(&self) -> bool {
        self.running
            .as_ref()
            .is_some_and(|running| running.token.is_cancelled())
    }

    fn ensure_open(&self) -> AppResult<()> {
        if self.ended {
            return Err(AppError::asr("the recognition session has already ended"));
        }
        if self.is_cancelled() {
            return Err(cancelled());
        }
        Ok(())
    }

    /// Drops the backend session before releasing the model guard so worker pipes return before
    /// usability is inspected or `in_use` drops to zero.
    fn release_resources(&mut self) {
        self.ended = true;
        drop(self.session.take());
        if let Some(held) = self.held.take() {
            let model = Arc::clone(&held.model);
            drop(held);
            self.engine.discard_if_unusable(&model);
        }
        drop(self.running.take());
    }

    fn timings(&self) -> StageTimings {
        let mut timings = StageTimings::default();
        if let Some(load_ms) = self.load_ms {
            timings.record(STAGE_MODEL_LOAD, load_ms);
        }
        let elapsed = self
            .engine
            .monotonic_ms()
            .saturating_sub(self.started_monotonic_ms);
        timings.record(STAGE_RECOGNITION, elapsed);
        timings
    }

    fn build_transcript(
        &self,
        stable_segments: Vec<String>,
        pending: Option<String>,
        is_partial: bool,
    ) -> AppResult<Transcript> {
        let duration_ms = self.engine.duration_ms(self.samples_pushed);
        let mut segments = Vec::with_capacity(stable_segments.len() + usize::from(is_partial));
        for text in stable_segments {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                segments.push(
                    TranscriptSegment::new(trimmed.to_owned(), 0, duration_ms)?.with_final(true),
                );
            }
        }
        if is_partial && let Some(text) = pending {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                segments.push(
                    TranscriptSegment::new(trimmed.to_owned(), 0, duration_ms)?.with_final(false),
                );
            }
        }

        let raw_text = segments
            .iter()
            .map(|seg| seg.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");

        let mut transcript = if is_partial {
            Transcript::partial(
                self.transcript_id.clone(),
                raw_text,
                self.opts.languages.clone(),
            )
        } else {
            Transcript::new(
                self.transcript_id.clone(),
                raw_text,
                self.opts.languages.clone(),
            )
        };
        transcript.segments = segments;
        transcript.audio_duration_ms = duration_ms;
        transcript.timings = self.timings();
        transcript.add_route(self.engine.route());
        Ok(transcript)
    }

    fn convert_partial(&self, partial: PartialSpeech) -> AppResult<Transcript> {
        self.build_transcript(partial.stable_segments, Some(partial.pending), true)
    }
}

impl AsrSession for StreamingSession {
    fn push_audio(&mut self, samples: &[f32]) -> AppResult<Option<Transcript>> {
        self.ensure_open()?;
        let new_total = self.samples_pushed.saturating_add(samples.len());
        self.engine.check_length(new_total)?;

        let outcome = match self.session.as_mut() {
            Some(session) => session.push_audio(samples),
            None => return Err(AppError::asr("the recognition session has already ended")),
        };
        match outcome {
            Ok(partial) => {
                self.samples_pushed = new_total;
                partial.map(|p| self.convert_partial(p)).transpose()
            }
            Err(err) => {
                self.release_resources();
                Err(err)
            }
        }
    }

    fn partial_transcript(&self) -> AppResult<Option<Transcript>> {
        if self.is_cancelled() {
            return Err(cancelled());
        }
        if self.ended {
            return Ok(None);
        }
        let Some(session) = self.session.as_ref() else {
            return Ok(None);
        };
        session
            .partial()?
            .map(|partial| self.convert_partial(partial))
            .transpose()
    }

    fn finish(&mut self) -> AppResult<Transcript> {
        self.ensure_open()?;
        let outcome = match self.session.as_mut() {
            Some(session) => session.finish(),
            None => return Err(AppError::asr("the recognition session has already ended")),
        };
        self.release_resources();
        let segments = outcome?;
        self.build_transcript(segments, None, false)
    }

    fn cancel(&mut self) -> AppResult<()> {
        if self.ended {
            return Ok(());
        }
        let outcome = match self.session.as_mut() {
            Some(session) => session.cancel(),
            None => Ok(()),
        };
        self.release_resources();
        outcome
    }
}

impl Drop for StreamingSession {
    fn drop(&mut self) {
        let _ = self.cancel();
    }
}
