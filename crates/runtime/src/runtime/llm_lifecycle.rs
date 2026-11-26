use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use dictation_api::LlmEngine;
use dictation_types::{ModelDescriptor, ModelId};

use super::Command;
use crate::LlmUnavailableKind;
use crate::llm::{ConnectedLlm, LocalSubprocess};

#[derive(Debug, Clone)]
pub(super) struct LlmConnectError {
    pub(super) kind: LlmUnavailableKind,
    pub(super) detail: Option<String>,
}

pub(super) struct LlmLoadedOutcome {
    pub(super) model_id: ModelId,
    pub(super) generation: u64,
    pub(super) descriptor: ModelDescriptor,
    pub(super) downloadable_local: bool,
    pub(super) result: Result<ConnectedLlm, LlmConnectError>,
}

pub(super) struct ActiveLlm {
    pub(super) runs_in_cloud: bool,
    pub(super) downloadable_local: bool,
    /// Snapshot of the descriptor used to build `engine` so edits to custom models reconnect.
    pub(super) descriptor: Option<ModelDescriptor>,
    pub(super) engine: Arc<dyn LlmEngine>,
    pub(super) subprocess: Option<LocalSubprocess>,
}

impl ActiveLlm {
    pub(super) fn stop_subprocess(&self) {
        self.engine.interrupt();
        if let Some(subprocess) = &self.subprocess {
            subprocess.close();
        }
    }
}

pub(super) struct PendingLlm {
    pub(super) generation: u64,
    pub(super) descriptor: ModelDescriptor,
    subprocess: LocalSubprocess,
    cancelled: Arc<AtomicBool>,
    done: Arc<(Mutex<bool>, Condvar)>,
}

impl PendingLlm {
    /// Spawns a background thread to probe `subprocess` and send [`Command::LlmLoaded`] back to
    /// the worker thread. Calling [`Self::cancel`] closes the helper pool so even a subprocess
    /// still mid-spawn is killed immediately upon registration.
    pub(super) fn spawn(
        model_id: ModelId,
        generation: u64,
        descriptor: ModelDescriptor,
        subprocess: LocalSubprocess,
        commands: Sender<Command>,
    ) -> Self {
        let cancelled = Arc::new(AtomicBool::new(false));
        let done = Arc::new((Mutex::new(false), Condvar::new()));
        let downloadable_local = !descriptor.provided_by_system && !descriptor.runs_in_cloud;
        let pending = Self {
            generation,
            descriptor: descriptor.clone(),
            subprocess: subprocess.clone(),
            cancelled: Arc::clone(&cancelled),
            done: Arc::clone(&done),
        };
        thread::spawn(move || {
            let _signal = SignalOnDrop(done);
            if cancelled.load(Ordering::SeqCst) {
                subprocess.close();
                return;
            }
            let result = subprocess
                .connect()
                .map_err(|(kind, detail)| LlmConnectError { kind, detail });
            if cancelled.load(Ordering::SeqCst) {
                if let Ok(connected) = result {
                    connected.engine.interrupt();
                    if let Some(sub) = connected.subprocess {
                        sub.close();
                    }
                }
                subprocess.close();
                return;
            }
            let _ = commands.send(Command::LlmLoaded(Box::new(LlmLoadedOutcome {
                model_id,
                generation,
                descriptor,
                downloadable_local,
                result,
            })));
        });
        pending
    }

    pub(super) fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        self.subprocess.close();
    }

    pub(super) fn cancel_and_wait(&self, poll: Duration) {
        self.cancel();
        let (lock, condvar) = &*self.done;
        let mut finished = lock.lock().unwrap_or_else(PoisonError::into_inner);
        while !*finished {
            self.subprocess.interrupt();
            let (next, _) = condvar
                .wait_timeout(finished, poll)
                .unwrap_or_else(PoisonError::into_inner);
            finished = next;
        }
        self.subprocess.close();
    }
}

struct SignalOnDrop(Arc<(Mutex<bool>, Condvar)>);

impl Drop for SignalOnDrop {
    fn drop(&mut self) {
        let (lock, condvar) = &*self.0;
        *lock.lock().unwrap_or_else(PoisonError::into_inner) = true;
        condvar.notify_all();
    }
}
