//! Tracks active subprocess operations and a single warm idle helper slot for reuse.

use std::io;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use dictation_types::{AppError, AppResult};

use crate::process::{HelperProcess, ProcessControl, RecvOutcome, lock};
use crate::wire::Request;

struct ActiveEntry {
    generation: u64,
    control: Arc<ProcessControl>,
}

struct ActivePool {
    closed: bool,
    entries: Vec<ActiveEntry>,
}

/// Manages active helper operations and caches one healthy idle helper between requests.
pub(crate) struct HelperPool {
    label: &'static str,
    next_generation: AtomicU64,
    idle: Mutex<Option<HelperProcess>>,
    active: Mutex<ActivePool>,
}

impl HelperPool {
    pub(crate) fn new(label: &'static str) -> Self {
        Self {
            label,
            next_generation: AtomicU64::new(1),
            idle: Mutex::new(None),
            active: Mutex::new(ActivePool {
                closed: false,
                entries: Vec::new(),
            }),
        }
    }

    pub(crate) fn is_closed(&self) -> bool {
        lock(&self.active).closed
    }

    pub(crate) fn activate(&self, mut worker: HelperProcess) -> AppResult<ActiveOperation<'_>> {
        let generation = self.next_generation.fetch_add(1, Ordering::Relaxed);
        let mut active = lock(&self.active);
        if active.closed {
            drop(active);
            worker.stop();
            return Err(AppError::cancelled(format!(
                "{} helper was closed before activation",
                self.label
            )));
        }
        if !worker.begin_operation(generation) {
            drop(active);
            worker.stop();
            return Err(AppError::internal(format!(
                "fresh {} helper could not enter active state",
                self.label
            )));
        }
        let control = worker.control();
        active.entries.push(ActiveEntry {
            generation,
            control,
        });
        drop(active);
        Ok(ActiveOperation {
            pool: self,
            generation,
            worker: Some(worker),
        })
    }

    pub(crate) fn try_take_idle(&self) -> Option<ActiveOperation<'_>> {
        let mut worker = lock(&self.idle).take()?;
        if !worker.is_alive_for_reuse() {
            worker.stop();
            return None;
        }
        self.activate(worker).ok()
    }

    pub(crate) fn interrupt(&self) {
        let targets: Vec<(u64, Arc<ProcessControl>)> = lock(&self.active)
            .entries
            .iter()
            .map(|entry| (entry.generation, Arc::clone(&entry.control)))
            .collect();
        for (generation, control) in targets {
            control.cancel(generation);
        }
    }

    /// Permanently closes this pool: stops any cached idle helper, cancels every active
    /// operation, and causes any in-flight subprocess that finishes spawning afterward to be
    /// stopped immediately on registration.
    pub(crate) fn close(&self) {
        let targets: Vec<(u64, Arc<ProcessControl>)> = {
            let mut active = lock(&self.active);
            active.closed = true;
            active
                .entries
                .iter()
                .map(|entry| (entry.generation, Arc::clone(&entry.control)))
                .collect()
        };
        for (generation, control) in targets {
            control.cancel(generation);
        }
        self.shutdown();
    }

    pub(crate) fn shutdown(&self) {
        let worker = lock(&self.idle).take();
        if let Some(mut worker) = worker {
            worker.stop();
        }
    }

    fn unregister(&self, generation: u64) {
        lock(&self.active)
            .entries
            .retain(|entry| entry.generation != generation);
    }

    fn park_idle(&self, mut worker: HelperProcess) {
        if !self.is_closed() {
            let mut idle = lock(&self.idle);
            if idle.is_none() && !self.is_closed() {
                *idle = Some(worker);
                return;
            }
        }
        worker.stop();
    }
}

pub(crate) struct ActiveOperation<'a> {
    pool: &'a HelperPool,
    generation: u64,
    worker: Option<HelperProcess>,
}

impl ActiveOperation<'_> {
    pub(crate) fn send_request(&mut self, request: &Request) -> io::Result<()> {
        let Some(worker) = self.worker.as_mut() else {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                format!("{} operation has no worker", self.pool.label),
            ));
        };
        worker.send_request(request)
    }

    pub(crate) fn send_line(&mut self, json_line: &[u8]) -> io::Result<()> {
        let Some(worker) = self.worker.as_mut() else {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                format!("{} operation has no worker", self.pool.label),
            ));
        };
        worker.send_line(json_line)
    }

    pub(crate) fn recv_payload(&mut self, timeout_ms: u64, stage: &str) -> AppResult<Vec<u8>> {
        let label = self.pool.label;
        let outcome = match self.worker.as_ref() {
            Some(worker) => worker.recv_reply(Duration::from_millis(timeout_ms)),
            None => RecvOutcome::Eof,
        };
        match outcome {
            RecvOutcome::Line(payload) => Ok(payload),
            RecvOutcome::Eof => {
                let status = self.stop_now();
                Err(AppError::llm(format!(
                    "{label} helper exited during {stage} ({status})"
                )))
            }
            RecvOutcome::IoError(err) => {
                let status = self.stop_now();
                Err(AppError::llm(format!(
                    "failed reading {stage} from {label} helper ({err}; {status})"
                )))
            }
            RecvOutcome::TimedOut => {
                self.stop_now();
                Err(AppError::timeout(format!(
                    "{label} helper produced no output during {stage} within {timeout_ms} ms"
                )))
            }
            RecvOutcome::Cancelled => {
                self.stop_now();
                Err(AppError::cancelled(format!(
                    "{label} {stage} was cancelled"
                )))
            }
        }
    }

    pub(crate) fn is_cancelled(&self) -> bool {
        self.worker
            .as_ref()
            .is_some_and(|worker| worker.control().is_cancelled())
    }

    pub(crate) fn finish_reusable(mut self) {
        self.pool.unregister(self.generation);
        if let Some(mut worker) = self.worker.take() {
            if worker.finish_operation_to_idle(self.generation) {
                self.pool.park_idle(worker);
            } else {
                worker.stop();
            }
        }
    }

    fn stop_now(&mut self) -> String {
        self.pool.unregister(self.generation);
        match self.worker.take() {
            Some(mut worker) => worker.stop(),
            None => "already stopped".to_owned(),
        }
    }

    pub(crate) fn abort(mut self) -> String {
        self.stop_now()
    }
}

impl Drop for ActiveOperation<'_> {
    fn drop(&mut self) {
        if let Some(mut worker) = self.worker.take() {
            self.pool.unregister(self.generation);
            worker.stop();
        }
    }
}
