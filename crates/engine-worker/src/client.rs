use std::path::Path;
use std::process::ChildStdin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use asr_local::{
    BackendSpec, ModelBackend, RecognitionTimeoutTuning, RecognitionTuning, SpeechModel,
    StreamingSpeechSession,
};
use dictation_types::{AppError, AppResult, AsrOptions, CancelToken, ModelDescriptor, ProviderId};

use crate::command::WorkerCommand;
use crate::macos_version::{
    OsVersion, SYSTEM_SPEECH_ENGINE, current_macos_version, ensure_system_speech_os_supported,
    minimum_system_helper_macos_version,
};
use crate::pipe_slot::PipeSlot;
use crate::session_start::start_session;
use crate::wire::{LoadRequest, RecogniseRequest, Reply, Request};
use crate::worker::{
    LoadEnded, Pipes, Worker, WorkerProcess, load_in, lock, next_reply, send_to, stop,
};

/// One worker process per loaded model. A crash or hang shows up as a failed load or
/// recognition; the next load starts a fresh worker. Cancelling interrupts the in-flight request
/// first and only kills the worker if it does not respond within the configured grace period.
pub struct WorkerBackend {
    spec: Arc<dyn BackendSpec>,
    command: WorkerCommand,
    minimum_macos_version: Option<OsVersion>,
    host_macos_version: Option<OsVersion>,
}

impl WorkerBackend {
    /// `spec` only checks catalog entries here; models load in the worker, which must be
    /// built with the same engine.
    pub fn new(spec: Arc<dyn BackendSpec>, command: WorkerCommand) -> Self {
        let minimum_macos_version = (spec.engine_id().as_str() == SYSTEM_SPEECH_ENGINE)
            .then(minimum_system_helper_macos_version);
        Self {
            spec,
            command,
            minimum_macos_version,
            host_macos_version: current_macos_version(),
        }
    }

    /// Overrides the minimum macOS version gate before spawning the worker.
    pub fn with_minimum_macos_version(mut self, minimum: Option<OsVersion>) -> Self {
        self.minimum_macos_version = minimum;
        self
    }

    /// Overrides the detected host macOS version for testing version-gating branches.
    pub fn with_host_macos_version(mut self, version: Option<OsVersion>) -> Self {
        self.host_macos_version = version;
        self
    }
}

impl BackendSpec for WorkerBackend {
    fn engine_id(&self) -> ProviderId {
        self.spec.engine_id()
    }

    fn check(&self, model: &ModelDescriptor) -> AppResult<()> {
        self.spec.check(model)
    }
}

impl ModelBackend for WorkerBackend {
    fn load(
        &self,
        model: &ModelDescriptor,
        dir: &Path,
        tuning: &RecognitionTuning,
        cancel: &CancelToken,
    ) -> AppResult<Box<dyn SpeechModel>> {
        let dir = dir.to_str().ok_or_else(|| {
            AppError::validation("the model's folder has a name that cannot be passed on")
        })?;
        let request = Request::Load(Box::new(LoadRequest::new(model, dir.to_owned(), tuning)?));
        let stopped = || AppError::cancelled(format!("loading model {} was stopped", model.id));
        if cancel.is_cancelled() {
            return Err(stopped());
        }
        ensure_system_speech_os_supported(self.minimum_macos_version, self.host_macos_version)?;
        let mut worker = Worker::start(&self.command)?;
        let (reply, ended) = load_in(&mut worker, &request, tuning, cancel);
        match ended {
            Some(LoadEnded::Cancelled) => {
                stop(&worker.process);
                return Err(stopped());
            }
            Some(LoadEnded::TimedOut) => {
                stop(&worker.process);
                return Err(AppError::timeout(format!(
                    "model {} was not loaded within {} ms",
                    model.id, tuning.load_timeout_ms
                )));
            }
            None => {}
        }
        match reply {
            Ok(Some(Reply::Loaded)) => {
                let usable = Arc::new(AtomicBool::new(true));
                Ok(Box::new(WorkerModel {
                    pipes: Arc::new(PipeSlot::new(worker.pipes, Arc::clone(&usable))),
                    process: worker.process,
                    usable,
                    killed_for_cancel: Arc::new(AtomicBool::new(false)),
                    recognition_timeout: tuning.recognition_timeout.clone(),
                }))
            }
            Ok(Some(Reply::Failed(err))) => {
                stop(&worker.process);
                Err(err.into())
            }
            Ok(Some(
                Reply::Text(_)
                | Reply::TextSegments(_)
                | Reply::SessionStarted
                | Reply::Partial(_)
                | Reply::SessionFinished(_)
                | Reply::SessionCancelled
                | Reply::AssetStatus(_)
                | Reply::AssetProgress(_)
                | Reply::AssetInstalled(_)
                | Reply::AssetInstallCancelled
                | Reply::AssetReleased(_),
            )) => {
                stop(&worker.process);
                Err(
                    AppError::internal("the worker answered a load with an unexpected reply")
                        .with_retryable(true),
                )
            }
            Ok(None) => Err(AppError::asr(format!(
                "the recognition engine stopped while loading model {} ({}); its files may be \
                 damaged or not what the catalog says",
                model.id,
                stop(&worker.process)
            ))
            .with_retryable(true)),
            Err(err) => {
                stop(&worker.process);
                Err(err.with_retryable(true))
            }
        }
    }
}

/// Dropping it ends the worker.
struct WorkerModel {
    pipes: Arc<PipeSlot>,
    process: Arc<WorkerProcess>,
    /// Cleared once the worker is gone or killed after a timeout/unresponsive cancel.
    usable: Arc<AtomicBool>,
    /// Set before `usable` is cleared only when the worker was killed for a cancellation.
    killed_for_cancel: Arc<AtomicBool>,
    recognition_timeout: RecognitionTimeoutTuning,
}

#[derive(Default)]
struct RecogniseWatch {
    done: bool,
    request_sent: bool,
    cancelled: bool,
    timed_out: bool,
    killed: bool,
}

impl WorkerModel {
    fn worker_gone(&self, cause: &str) -> AppError {
        self.pipes.mark_unusable();
        let ended = stop(&self.process);
        AppError::asr(format!(
            "the recognition engine stopped in the middle of a recognition ({cause}; {ended})"
        ))
        .with_retryable(true)
    }

    fn run_recognise(
        &self,
        pipes: Pipes,
        request: &Request,
        samples: &[f32],
        timeout: Duration,
        cancel_grace: Duration,
        cancel: &CancelToken,
    ) -> (AppResult<Option<Reply>>, Option<Pipes>, bool, bool, bool) {
        let (mut to_worker, mut from_worker) = pipes.into_parts();
        let to_worker_slot: Mutex<Option<ChildStdin>> = Mutex::new(None);
        let shared = Arc::new((Mutex::new(RecogniseWatch::default()), Condvar::new()));
        let watch = {
            let shared = Arc::clone(&shared);
            cancel.on_cancel(move || {
                let mut state = lock(&shared.0);
                if !state.done && !state.cancelled {
                    state.cancelled = true;
                    shared.1.notify_all();
                }
            })
        };

        let reply = thread::scope(|scope| {
            let shared_ref = &shared;
            let to_worker_ref = &to_worker_slot;
            let pipes_ref = &self.pipes;
            let process_ref = &self.process;
            let killed_for_cancel_ref = &self.killed_for_cancel;
            scope.spawn(move || {
                let recognition_deadline = Instant::now() + timeout;
                let mut cancel_deadline: Option<Instant> = None;
                let mut cancel_sent = false;
                let mut state = lock(&shared_ref.0);
                while !state.done {
                    let now = Instant::now();
                    if state.cancelled {
                        if !cancel_sent && state.request_sent {
                            cancel_sent = true;
                            drop(state);
                            if let Some(stdin) = lock(to_worker_ref).as_mut() {
                                let _ = send_to(stdin, &Request::CancelRecognise, &[]);
                            }
                            state = lock(&shared_ref.0);
                            continue;
                        }
                        let limit = *cancel_deadline
                            .get_or_insert_with(|| (now + cancel_grace).min(recognition_deadline));
                        if now >= limit {
                            state.killed = true;
                            killed_for_cancel_ref.store(true, Ordering::SeqCst);
                            pipes_ref.mark_unusable();
                            process_ref.kill();
                            break;
                        }
                        let (guard, _) = shared_ref
                            .1
                            .wait_timeout(state, limit.saturating_duration_since(now))
                            .unwrap_or_else(PoisonError::into_inner);
                        state = guard;
                    } else if now >= recognition_deadline {
                        state.timed_out = true;
                        state.killed = true;
                        pipes_ref.mark_unusable();
                        process_ref.kill();
                        break;
                    } else {
                        let (guard, _) = shared_ref
                            .1
                            .wait_timeout(
                                state,
                                recognition_deadline.saturating_duration_since(now),
                            )
                            .unwrap_or_else(PoisonError::into_inner);
                        state = guard;
                    }
                }
            });

            let send_res = send_to(&mut to_worker, request, samples);
            *lock(&to_worker_slot) = Some(to_worker);
            {
                let mut state = lock(&shared.0);
                state.request_sent = true;
                shared.1.notify_all();
            }
            let reply = match send_res {
                Ok(()) => next_reply(&mut from_worker),
                Err(err) => Err(err),
            };
            {
                let mut state = lock(&shared.0);
                state.done = true;
                shared.1.notify_all();
            }
            reply
        });
        drop(watch);

        let returned_pipes = lock(&to_worker_slot)
            .take()
            .map(|stdin| Pipes::from_parts(stdin, from_worker));
        let state = lock(&shared.0);
        (
            reply,
            returned_pipes,
            state.timed_out,
            state.cancelled,
            state.killed,
        )
    }
    fn recognise_reply(
        &self,
        samples: &[f32],
        sample_rate_hz: u32,
        opts: &AsrOptions,
        cancel: &CancelToken,
    ) -> AppResult<Vec<String>> {
        let request =
            Request::Recognise(RecogniseRequest::new(samples.len(), sample_rate_hz, opts));
        let pipes = self.pipes.checkout(cancel)?;
        if cancel.is_cancelled() {
            self.pipes.checkin(pipes);
            return Err(AppError::cancelled("the recognition was stopped"));
        }
        if !self.is_usable() {
            self.pipes.mark_unusable();
            return Err(AppError::asr("the recognition worker is not running").with_retryable(true));
        }

        let timeout = self
            .recognition_timeout
            .limit_for_samples(samples.len(), sample_rate_hz);
        let cancel_grace = self.recognition_timeout.cancel_grace();
        let (reply, returned_pipes, timed_out, cancelled, killed) =
            self.run_recognise(pipes, &request, samples, timeout, cancel_grace, cancel);

        if timed_out {
            self.pipes.mark_unusable();
            stop(&self.process);
            return Err(AppError::timeout(format!(
                "recognition did not finish within {} ms",
                timeout.as_millis()
            )));
        }
        if cancelled || cancel.is_cancelled() {
            if !killed
                && self.usable.load(Ordering::SeqCst)
                && matches!(
                    reply,
                    Ok(Some(
                        Reply::Text(_) | Reply::TextSegments(_) | Reply::Failed(_)
                    ))
                )
                && let Some(pipes) = returned_pipes
            {
                self.pipes.checkin(pipes);
            } else {
                self.killed_for_cancel.store(true, Ordering::SeqCst);
                self.pipes.mark_unusable();
                stop(&self.process);
            }
            return Err(AppError::cancelled("the recognition was stopped"));
        }
        if !self.usable.load(Ordering::SeqCst) {
            return Err(self.worker_gone("the worker is no longer running"));
        }
        match (reply, returned_pipes) {
            (Ok(Some(Reply::Text(text))), Some(pipes)) => {
                self.pipes.checkin(pipes);
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    Ok(Vec::new())
                } else {
                    Ok(vec![trimmed.to_owned()])
                }
            }
            (Ok(Some(Reply::TextSegments(segments))), Some(pipes)) => {
                self.pipes.checkin(pipes);
                Ok(segments
                    .into_iter()
                    .map(|segment| segment.trim().to_owned())
                    .filter(|segment| !segment.is_empty())
                    .collect())
            }
            (Ok(Some(Reply::Failed(err))), Some(pipes)) => {
                self.pipes.checkin(pipes);
                Err(err.into())
            }
            (
                Ok(Some(
                    Reply::Loaded
                    | Reply::SessionStarted
                    | Reply::Partial(_)
                    | Reply::SessionFinished(_)
                    | Reply::SessionCancelled
                    | Reply::AssetStatus(_)
                    | Reply::AssetProgress(_)
                    | Reply::AssetInstalled(_)
                    | Reply::AssetInstallCancelled
                    | Reply::AssetReleased(_),
                )),
                _,
            ) => Err(self.worker_gone("it answered a recognition with an unexpected reply")),
            (Ok(None), _) => Err(self.worker_gone("the worker ended")),
            (Err(err), _) => Err(self.worker_gone(&err.to_string())),
            (_, None) => Err(self.worker_gone("the worker pipes were lost")),
        }
    }
}

impl SpeechModel for WorkerModel {
    /// Diagnostic fallback only; dictation uses `recognise_segments` and script-aware joining.
    fn recognise(
        &self,
        samples: &[f32],
        sample_rate_hz: u32,
        opts: &AsrOptions,
        cancel: &CancelToken,
    ) -> AppResult<String> {
        Ok(self
            .recognise_reply(samples, sample_rate_hz, opts, cancel)?
            .join(" "))
    }

    fn recognise_segments(
        &self,
        samples: &[f32],
        sample_rate_hz: u32,
        opts: &AsrOptions,
        cancel: &CancelToken,
    ) -> AppResult<Vec<String>> {
        self.recognise_reply(samples, sample_rate_hz, opts, cancel)
    }

    fn start_session(
        &self,
        sample_rate_hz: u32,
        opts: &AsrOptions,
        partial_min_interval_ms: u64,
        cancel: &CancelToken,
    ) -> AppResult<Box<dyn StreamingSpeechSession>> {
        if !self.is_usable() {
            self.pipes.mark_unusable();
            return Err(AppError::asr("the recognition worker is not running").with_retryable(true));
        }
        start_session(
            Arc::clone(&self.pipes),
            Arc::clone(&self.process),
            Arc::clone(&self.usable),
            Arc::clone(&self.killed_for_cancel),
            self.recognition_timeout.clone(),
            sample_rate_hz,
            opts,
            partial_min_interval_ms,
            cancel,
        )
    }

    /// Also asks the system, so a worker that ended while idle is noticed before use.
    fn is_usable(&self) -> bool {
        if self.usable.load(Ordering::SeqCst) && !matches!(self.process.try_wait(), Ok(None)) {
            self.pipes.mark_unusable();
        }
        self.usable.load(Ordering::SeqCst)
    }

    fn stopped_by_cancel(&self) -> bool {
        self.killed_for_cancel.load(Ordering::SeqCst)
    }
}

impl Drop for WorkerModel {
    fn drop(&mut self) {
        stop(&self.process);
    }
}

#[cfg(test)]
#[path = "client_tests.rs"]
mod tests;
