use std::io::BufReader;
use std::process::{ChildStdin, ChildStdout};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use asr_local::{PartialSpeech, RecognitionTimeoutTuning, StreamingSpeechSession};
use dictation_types::{AppError, AppResult, CancelToken, CancelWatch};

use crate::pipe_slot::PipeSlot;
use crate::wire::{PushAudioRequest, Reply, Request};
use crate::worker::{Pipes, WorkerProcess, lock, next_reply, send_to, stop};

enum Terminal {
    Finished(Vec<String>),
    Cancelled,
    Failed(AppError),
    Broken(String),
}

#[derive(Default)]
pub(crate) struct ReaderState {
    latest: Option<PartialSpeech>,
    revision: u64,
    terminal: Option<Terminal>,
    cancel_requested: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WaitOutcome {
    Arrived,
    TimedOut,
    KilledForCancel,
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn open_streaming_session(
    slot: Arc<PipeSlot>,
    process: Arc<WorkerProcess>,
    usable: Arc<AtomicBool>,
    killed_for_cancel: Arc<AtomicBool>,
    recognition_timeout: RecognitionTimeoutTuning,
    sample_rate_hz: u32,
    pipes: Pipes,
    state: Arc<(Mutex<ReaderState>, Condvar)>,
    cancel: &CancelToken,
) -> AppResult<Box<dyn StreamingSpeechSession>> {
    let (to_worker, from_worker) = pipes.into_parts();
    let cancel_watch = {
        let state = Arc::clone(&state);
        cancel.on_cancel(move || {
            lock(&state.0).cancel_requested = true;
            state.1.notify_all();
        })
    };
    let reader_state = Arc::clone(&state);
    let reader = match thread::Builder::new()
        .name("engine-worker-stream-reader".to_owned())
        .spawn(move || read_loop(from_worker, &reader_state))
    {
        Ok(reader) => reader,
        Err(err) => {
            drop(cancel_watch);
            slot.mark_unusable();
            stop(&process);
            return Err(AppError::internal(format!(
                "could not spawn worker reader thread: {err}"
            )));
        }
    };

    Ok(Box::new(WorkerStreamingSession {
        slot,
        process,
        usable,
        killed_for_cancel,
        recognition_timeout,
        sample_rate_hz,
        samples_pushed: 0,
        to_worker: Some(to_worker),
        reader: Some(reader),
        state,
        cancel: cancel.clone(),
        cancel_watch: Some(cancel_watch),
        last_reported_revision: 0,
        ended: false,
    }))
}

fn read_loop(
    mut from_worker: BufReader<ChildStdout>,
    state: &(Mutex<ReaderState>, Condvar),
) -> Option<BufReader<ChildStdout>> {
    loop {
        let terminal = match next_reply(&mut from_worker) {
            Ok(Some(Reply::Partial(partial))) => {
                let mut guard = lock(&state.0);
                guard.latest = Some(partial.into());
                guard.revision = guard.revision.saturating_add(1);
                continue;
            }
            Ok(Some(Reply::SessionFinished(segments))) => (Terminal::Finished(segments), true),
            Ok(Some(Reply::SessionCancelled)) => (Terminal::Cancelled, true),
            Ok(Some(Reply::Failed(err))) => (Terminal::Failed(err.into()), true),
            Ok(Some(other)) => (
                Terminal::Broken(format!(
                    "unexpected reply during streaming session: {other:?}"
                )),
                false,
            ),
            Ok(None) => (Terminal::Broken("the worker ended".to_owned()), false),
            Err(err) => (Terminal::Broken(err.to_string()), false),
        };
        lock(&state.0).terminal = Some(terminal.0);
        state.1.notify_all();
        return terminal.1.then_some(from_worker);
    }
}

struct WorkerStreamingSession {
    slot: Arc<PipeSlot>,
    process: Arc<WorkerProcess>,
    usable: Arc<AtomicBool>,
    killed_for_cancel: Arc<AtomicBool>,
    recognition_timeout: RecognitionTimeoutTuning,
    sample_rate_hz: u32,
    samples_pushed: usize,
    to_worker: Option<ChildStdin>,
    reader: Option<JoinHandle<Option<BufReader<ChildStdout>>>>,
    state: Arc<(Mutex<ReaderState>, Condvar)>,
    cancel: CancelToken,
    cancel_watch: Option<CancelWatch>,
    last_reported_revision: u64,
    ended: bool,
}

impl WorkerStreamingSession {
    fn worker_gone(&mut self, cause: &str) -> AppError {
        self.ended = true;
        self.cancel_watch.take();
        self.slot.mark_unusable();
        self.to_worker.take();
        let ended = stop(&self.process);
        self.join_reader();
        AppError::asr(format!(
            "the recognition engine stopped in the middle of a recognition ({cause}; {ended})"
        ))
        .with_retryable(true)
    }

    fn join_reader(&mut self) -> Option<BufReader<ChildStdout>> {
        self.reader
            .take()
            .and_then(|handle| handle.join().ok().flatten())
    }

    fn return_or_stop(&mut self, from_worker: Option<BufReader<ChildStdout>>) {
        if self.usable.load(Ordering::SeqCst)
            && let (Some(to_worker), Some(from_worker)) = (self.to_worker.take(), from_worker)
        {
            self.slot.checkin(Pipes::from_parts(to_worker, from_worker));
        } else {
            self.slot.mark_unusable();
            self.to_worker.take();
            stop(&self.process);
        }
    }

    fn wait_terminal(&self, limit: Duration, honour_cancel_grace: bool) -> WaitOutcome {
        let deadline = Instant::now() + limit;
        let cancel_grace = self.recognition_timeout.cancel_grace();
        let mut cancel_deadline: Option<Instant> = None;
        let mut guard = lock(&self.state.0);
        while guard.terminal.is_none() {
            let now = Instant::now();
            let cancelled =
                honour_cancel_grace && (guard.cancel_requested || self.cancel.is_cancelled());
            let target = if cancelled {
                *cancel_deadline.get_or_insert_with(|| (now + cancel_grace).min(deadline))
            } else {
                deadline
            };
            if now >= target {
                if cancelled {
                    self.killed_for_cancel.store(true, Ordering::SeqCst);
                }
                self.slot.mark_unusable();
                self.process.kill();
                return if cancelled {
                    WaitOutcome::KilledForCancel
                } else {
                    WaitOutcome::TimedOut
                };
            }
            let (next, _) = self
                .state
                .1
                .wait_timeout(guard, target.saturating_duration_since(now))
                .unwrap_or_else(PoisonError::into_inner);
            guard = next;
        }
        WaitOutcome::Arrived
    }

    fn check_cancelled(&mut self) -> AppResult<()> {
        if self.cancel.is_cancelled() || lock(&self.state.0).cancel_requested {
            let _ = self.cancel();
            return Err(AppError::cancelled("the recognition was stopped"));
        }
        if !self.usable.load(Ordering::SeqCst) {
            return Err(self.worker_gone("the worker is no longer running"));
        }
        Ok(())
    }

    /// Surfaces an error that arrived asynchronously while streaming audio. Because audio pushes
    /// may already be in flight on stdin, the worker is discarded so framing cannot drift.
    fn take_early_terminal(&mut self) -> Option<AppError> {
        let terminal = lock(&self.state.0).terminal.take()?;
        self.ended = true;
        self.cancel_watch.take();
        self.slot.mark_unusable();
        self.to_worker.take();
        let ended = stop(&self.process);
        self.join_reader();
        match terminal {
            Terminal::Failed(err) => Some(err),
            Terminal::Broken(cause) => Some(
                AppError::asr(format!(
                    "the recognition engine stopped in the middle of a recognition ({cause}; {ended})"
                ))
                .with_retryable(true),
            ),
            Terminal::Finished(_) | Terminal::Cancelled => Some(
                AppError::asr(format!(
                    "the recognition engine ended the streaming session before finish ({ended})"
                ))
                .with_retryable(true),
            ),
        }
    }
}

impl StreamingSpeechSession for WorkerStreamingSession {
    fn push_audio(&mut self, samples: &[f32]) -> AppResult<Option<PartialSpeech>> {
        if self.ended {
            return Err(AppError::asr("the recognition session has already ended"));
        }
        self.check_cancelled()?;
        if let Some(err) = self.take_early_terminal() {
            return Err(err);
        }

        if !samples.is_empty() {
            let request = Request::PushAudio(PushAudioRequest {
                samples: samples.len(),
            });
            let write_outcome = match self.to_worker.as_mut() {
                Some(to_worker) => send_to(to_worker, &request, samples),
                None => Err(AppError::asr("the recognition session has already ended")),
            };
            if let Err(err) = write_outcome {
                self.check_cancelled()?;
                if let Some(early) = self.take_early_terminal() {
                    return Err(early);
                }
                return Err(self.worker_gone(&err.to_string()));
            }
            self.samples_pushed = self.samples_pushed.saturating_add(samples.len());
        }

        self.check_cancelled()?;
        if let Some(err) = self.take_early_terminal() {
            return Err(err);
        }

        let guard = lock(&self.state.0);
        if guard.revision > self.last_reported_revision {
            self.last_reported_revision = guard.revision;
            Ok(guard.latest.clone())
        } else {
            Ok(None)
        }
    }

    fn partial(&self) -> AppResult<Option<PartialSpeech>> {
        if self.cancel.is_cancelled() || !self.usable.load(Ordering::SeqCst) {
            return Err(AppError::cancelled("the recognition was stopped"));
        }
        if self.ended {
            return Ok(None);
        }
        let guard = lock(&self.state.0);
        if let Some(terminal) = &guard.terminal {
            return match terminal {
                Terminal::Failed(err) => Err(err.clone()),
                Terminal::Broken(cause) => Err(AppError::asr(format!(
                    "the recognition engine stopped in the middle of a recognition ({cause})"
                ))
                .with_retryable(true)),
                Terminal::Finished(_) | Terminal::Cancelled => Ok(None),
            };
        }
        Ok(guard.latest.clone())
    }

    fn finish(&mut self) -> AppResult<Vec<String>> {
        if self.ended {
            return Err(AppError::asr("the recognition session has already ended"));
        }
        self.check_cancelled()?;
        if let Some(err) = self.take_early_terminal() {
            return Err(err);
        }

        self.ended = true;
        let write_outcome = match self.to_worker.as_mut() {
            Some(to_worker) => send_to(to_worker, &Request::FinishSession, &[]),
            None => Err(AppError::asr("the recognition session has already ended")),
        };
        if let Err(err) = write_outcome {
            self.check_cancelled()?;
            if let Some(early) = self.take_early_terminal() {
                return Err(early);
            }
            return Err(self.worker_gone(&err.to_string()));
        }

        let limit = self
            .recognition_timeout
            .limit_for_samples(self.samples_pushed, self.sample_rate_hz);
        let wait = self.wait_terminal(limit, true);
        let from_worker = self.join_reader();
        self.cancel_watch.take();

        if wait == WaitOutcome::TimedOut {
            self.slot.mark_unusable();
            self.to_worker.take();
            stop(&self.process);
            return Err(AppError::timeout(format!(
                "streaming recognition did not finish within {} ms",
                limit.as_millis()
            )));
        }

        let terminal = lock(&self.state.0).terminal.take();
        if wait == WaitOutcome::KilledForCancel || self.cancel.is_cancelled() {
            let aligned = matches!(
                terminal,
                Some(Terminal::Finished(_) | Terminal::Failed(_) | Terminal::Cancelled)
            );
            if wait == WaitOutcome::Arrived && aligned {
                self.return_or_stop(from_worker);
            } else {
                self.killed_for_cancel.store(true, Ordering::SeqCst);
                self.slot.mark_unusable();
                self.to_worker.take();
                stop(&self.process);
            }
            return Err(AppError::cancelled("the recognition was stopped"));
        }

        match terminal {
            Some(Terminal::Finished(segments)) => {
                self.return_or_stop(from_worker);
                Ok(segments)
            }
            Some(Terminal::Failed(err)) => {
                self.return_or_stop(from_worker);
                Err(err)
            }
            Some(Terminal::Broken(cause)) => Err(self.worker_gone(&cause)),
            Some(Terminal::Cancelled) => {
                Err(self.worker_gone("it answered a finish with a cancel"))
            }
            None => Err(self.worker_gone("the worker ended")),
        }
    }

    fn cancel(&mut self) -> AppResult<()> {
        if self.ended {
            return Ok(());
        }
        self.ended = true;

        if !self.usable.load(Ordering::SeqCst) {
            self.cancel_watch.take();
            self.slot.mark_unusable();
            self.to_worker.take();
            stop(&self.process);
            self.join_reader();
            return Ok(());
        }

        let early_ended = lock(&self.state.0).terminal.is_some();
        let sent = !early_ended
            && self
                .to_worker
                .as_mut()
                .is_some_and(|to_worker| send_to(to_worker, &Request::CancelSession, &[]).is_ok());

        if !sent {
            self.cancel_watch.take();
            if !early_ended {
                self.killed_for_cancel.store(true, Ordering::SeqCst);
            }
            self.slot.mark_unusable();
            self.to_worker.take();
            stop(&self.process);
            self.join_reader();
            return Ok(());
        }

        let wait = self.wait_terminal(self.recognition_timeout.cancel_grace(), false);
        let from_worker = self.join_reader();
        self.cancel_watch.take();
        let terminal = lock(&self.state.0).terminal.take();

        if wait == WaitOutcome::Arrived && matches!(terminal, Some(Terminal::Cancelled)) {
            self.return_or_stop(from_worker);
        } else {
            self.killed_for_cancel.store(true, Ordering::SeqCst);
            self.slot.mark_unusable();
            self.to_worker.take();
            stop(&self.process);
        }
        Ok(())
    }
}

impl Drop for WorkerStreamingSession {
    fn drop(&mut self) {
        let _ = self.cancel();
    }
}
