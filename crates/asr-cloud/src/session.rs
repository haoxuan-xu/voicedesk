//! Synchronous `AsrSession` handle backed by the streaming WebSocket worker thread.

use std::sync::mpsc as std_mpsc;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use dictation_api::{AsrSession, Clock};
use dictation_types::{
    AppError, AppResult, AsrOptions, CancelToken, ModelId, ProviderId, RequestRoute, SecretString,
    StageTimings, Transcript, TranscriptId,
};
use tokio::sync::mpsc;

use crate::config::CloudAsrConfig;
use crate::model_facts::CloudModelSpec;
use crate::pcm::{chunk_size_bytes, encode_samples, samples_duration_ms, silence_bytes};
use crate::protocol::build_protocol;
use crate::session_worker::{SessionCommand, SharedState, WorkerParams, lock_shared, run_worker};

pub(crate) const STAGE_RECOGNITION: &str = "asr";

type DropCallback = Box<dyn FnOnce(&CancelToken) + Send>;

/// Unregisters a session's cancel token from the owning engine when dropped.
pub(crate) struct RunningGuard {
    token: CancelToken,
    on_drop: Option<DropCallback>,
}

impl RunningGuard {
    pub(crate) fn new(
        token: CancelToken,
        on_drop: impl FnOnce(&CancelToken) + Send + 'static,
    ) -> Self {
        Self {
            token,
            on_drop: Some(Box::new(on_drop)),
        }
    }

    pub(crate) fn token(&self) -> &CancelToken {
        &self.token
    }
}

impl Drop for RunningGuard {
    fn drop(&mut self) {
        if let Some(cleanup) = self.on_drop.take() {
            cleanup(&self.token);
        }
    }
}

pub(crate) struct CloudSession {
    model_id: ModelId,
    provider_id: ProviderId,
    spec: CloudModelSpec,
    config: CloudAsrConfig,
    opts: AsrOptions,
    clock: Arc<dyn Clock>,
    transcript_id: TranscriptId,
    started_monotonic_ms: u64,
    user_audio_samples: usize,
    last_reported_revision: u64,
    ended: bool,
    shared: Arc<Mutex<SharedState>>,
    cmd_tx: Option<mpsc::UnboundedSender<SessionCommand>>,
    worker: Option<JoinHandle<()>>,
    running: RunningGuard,
}

impl CloudSession {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn connect(
        model_id: ModelId,
        provider_id: ProviderId,
        spec: CloudModelSpec,
        config: CloudAsrConfig,
        opts: AsrOptions,
        secret: SecretString,
        clock: Arc<dyn Clock>,
        transcript_id: TranscriptId,
        running: RunningGuard,
    ) -> AppResult<Self> {
        let protocol = build_protocol(&spec, &config, &opts)?;
        let plan = protocol.connection_plan()?;
        let started_monotonic_ms = clock.monotonic_ms();
        let shared = Arc::new(Mutex::new(SharedState::new(protocol)));
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let (ready_tx, ready_rx) = std_mpsc::sync_channel::<AppResult<()>>(1);

        let params = WorkerParams {
            plan,
            config: config.clone(),
            secret,
            cancel: running.token().clone(),
            shared: Arc::clone(&shared),
            cmd_rx,
            ready_tx,
        };

        let worker = thread::Builder::new()
            .name("asr-cloud-session".to_owned())
            .spawn(move || run_worker(params))
            .map_err(|err| AppError::internal(format!("could not spawn session thread: {err}")))?;

        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                model_id,
                provider_id,
                spec,
                config,
                opts,
                clock,
                transcript_id,
                started_monotonic_ms,
                user_audio_samples: 0,
                last_reported_revision: 0,
                ended: false,
                shared,
                cmd_tx: Some(cmd_tx),
                worker: Some(worker),
                running,
            }),
            Ok(Err(err)) => {
                let _ = worker.join();
                Err(err)
            }
            Err(_) => {
                let _ = worker.join();
                Err(AppError::internal(
                    "cloud recognition worker stopped while connecting",
                ))
            }
        }
    }

    fn ensure_open(&self) -> AppResult<()> {
        if self.ended {
            return Err(AppError::asr("the recognition session has already ended"));
        }
        if self.running.token().is_cancelled() {
            return Err(AppError::cancelled("the recognition was stopped"));
        }
        Ok(())
    }

    fn check_length(&self, total_samples: usize) -> AppResult<()> {
        let rate = self.spec.caps.sample_rate_hz as usize;
        match self.spec.caps.max_duration_secs {
            Some(max_secs) if total_samples > (max_secs as usize).saturating_mul(rate) => {
                Err(AppError::validation(format!(
                    "this piece of audio is longer than the {max_secs} s model {} takes at once; \
                     cut longer recordings into pieces",
                    self.model_id
                )))
            }
            _ => Ok(()),
        }
    }

    fn join_worker(&mut self) {
        self.cmd_tx.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }

    fn take_fatal_error(&mut self) -> Option<AppError> {
        let err = lock_shared(&self.shared).error.clone();
        if err.is_some() {
            self.ended = true;
            self.join_worker();
        }
        err
    }

    fn route(&self) -> RequestRoute {
        RequestRoute::remote(
            STAGE_RECOGNITION,
            self.provider_id.clone(),
            Some(self.model_id.clone()),
            self.spec.endpoint.clone(),
        )
    }

    fn timings(&self) -> StageTimings {
        let mut timings = StageTimings::default();
        let elapsed = self
            .clock
            .monotonic_ms()
            .saturating_sub(self.started_monotonic_ms);
        timings.record(STAGE_RECOGNITION, elapsed);
        timings
    }

    fn audio_duration_ms(&self) -> u64 {
        samples_duration_ms(self.user_audio_samples, self.spec.caps.sample_rate_hz)
    }

    fn build_snapshot(&self, is_partial: bool) -> AppResult<(u64, Transcript)> {
        let state = lock_shared(&self.shared);
        let revision = state.protocol.revision();
        let transcript = state.protocol.build_transcript(
            self.transcript_id.clone(),
            self.opts.languages.clone(),
            self.audio_duration_ms(),
            self.route(),
            self.timings(),
            is_partial,
        )?;
        Ok((revision, transcript))
    }

    fn fail_from_closed_worker(&mut self) -> AppError {
        self.ended = true;
        self.join_worker();
        if let Some(err) = lock_shared(&self.shared).error.clone() {
            return err;
        }
        if self.running.token().is_cancelled() {
            return AppError::cancelled("the recognition was stopped");
        }
        AppError::network("remote recognition session closed unexpectedly")
    }
}

impl AsrSession for CloudSession {
    fn push_audio(&mut self, samples: &[f32]) -> AppResult<Option<Transcript>> {
        self.ensure_open()?;
        let new_total = self.user_audio_samples.saturating_add(samples.len());
        self.check_length(new_total)?;

        if let Some(err) = self.take_fatal_error() {
            return Err(err);
        }

        if !samples.is_empty() {
            let encoded = encode_samples(samples, self.spec.audio_encoding);
            let frame_bytes = chunk_size_bytes(
                self.spec.caps.sample_rate_hz,
                self.config.audio_chunk_ms,
                self.spec.audio_encoding,
            );
            for chunk in encoded.chunks(frame_bytes) {
                let sent = self
                    .cmd_tx
                    .as_ref()
                    .is_some_and(|tx| tx.send(SessionCommand::Audio(chunk.to_vec())).is_ok());
                if !sent {
                    return Err(self.fail_from_closed_worker());
                }
            }
            self.user_audio_samples = new_total;
        }

        if let Some(err) = self.take_fatal_error() {
            return Err(err);
        }

        let current_revision = lock_shared(&self.shared).protocol.revision();
        if current_revision > self.last_reported_revision {
            let (revision, transcript) = self.build_snapshot(true)?;
            self.last_reported_revision = revision;
            Ok(Some(transcript))
        } else {
            Ok(None)
        }
    }

    fn partial_transcript(&self) -> AppResult<Option<Transcript>> {
        if self.running.token().is_cancelled() {
            return Err(AppError::cancelled("the recognition was stopped"));
        }
        let state = lock_shared(&self.shared);
        if let Some(err) = &state.error {
            return Err(err.clone());
        }
        if self.ended || state.protocol.revision() == 0 {
            return Ok(None);
        }
        let transcript = state.protocol.build_transcript(
            self.transcript_id.clone(),
            self.opts.languages.clone(),
            self.audio_duration_ms(),
            self.route(),
            self.timings(),
            true,
        )?;
        Ok(Some(transcript))
    }

    fn finish(&mut self) -> AppResult<Transcript> {
        self.ensure_open()?;
        if let Some(err) = self.take_fatal_error() {
            return Err(err);
        }

        let has_audio = self.user_audio_samples > 0;
        let trailing_silence_chunks = if has_audio && self.config.trailing_silence_ms > 0 {
            let silence = silence_bytes(
                self.spec.caps.sample_rate_hz,
                self.config.trailing_silence_ms,
                self.spec.audio_encoding,
            );
            let frame_bytes = chunk_size_bytes(
                self.spec.caps.sample_rate_hz,
                self.config.audio_chunk_ms,
                self.spec.audio_encoding,
            );
            silence.chunks(frame_bytes).map(ToOwned::to_owned).collect()
        } else {
            Vec::new()
        };

        let (reply_tx, reply_rx) = std_mpsc::sync_channel::<AppResult<()>>(1);
        let sent = self.cmd_tx.as_ref().is_some_and(|tx| {
            tx.send(SessionCommand::Finish {
                trailing_silence_chunks,
                has_audio,
                reply_tx,
            })
            .is_ok()
        });
        if !sent {
            self.ended = true;
            self.join_worker();
            if lock_shared(&self.shared).error.is_none()
                && lock_shared(&self.shared).protocol.is_stream_finished()
            {
                let (_, transcript) = self.build_snapshot(false)?;
                return Ok(transcript);
            }
            return Err(self.fail_from_closed_worker());
        }

        let outcome = match reply_rx.recv() {
            Ok(result) => result,
            Err(_) => Err(self.fail_from_closed_worker()),
        };

        self.ended = true;
        self.join_worker();
        outcome?;

        let (_, transcript) = self.build_snapshot(false)?;
        Ok(transcript)
    }

    fn cancel(&mut self) -> AppResult<()> {
        if self.ended {
            return Ok(());
        }
        self.ended = true;
        self.running.token().cancel();
        if let Some(tx) = self.cmd_tx.take() {
            let _ = tx.send(SessionCommand::Cancel);
        }
        self.join_worker();
        Ok(())
    }
}

impl Drop for CloudSession {
    fn drop(&mut self) {
        let _ = self.cancel();
    }
}
