//! Windows clipboard facade lazily starting a dedicated owner worker thread.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::Duration;

use dictation_types::{AppError, AppResult};

use crate::clipboard_contents::{ClipboardContents, ClipboardSnapshot};
#[cfg(target_os = "windows")]
use crate::config::PlatformConfig;
use crate::insertion_parts::{Clipboard, OwnershipToken, TextOffer};

pub(crate) struct RetryConfig {
    attempts: AtomicU32,
    interval_ms: AtomicU64,
    read_timeout_ms: AtomicU64,
}

impl RetryConfig {
    pub(crate) fn new(attempts: u32, interval_ms: u64, read_timeout_ms: u64) -> Self {
        Self {
            attempts: AtomicU32::new(attempts),
            interval_ms: AtomicU64::new(interval_ms),
            read_timeout_ms: AtomicU64::new(read_timeout_ms),
        }
    }

    pub(crate) fn set(&self, attempts: u32, interval_ms: u64) {
        self.attempts.store(attempts, Ordering::Relaxed);
        self.interval_ms.store(interval_ms, Ordering::Relaxed);
    }

    pub(crate) fn set_read_timeout(&self, timeout_ms: u64) {
        self.read_timeout_ms.store(timeout_ms, Ordering::Relaxed);
    }

    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    pub(crate) fn load(&self) -> (u32, u64) {
        (
            self.attempts.load(Ordering::Relaxed),
            self.interval_ms.load(Ordering::Relaxed),
        )
    }

    pub(crate) fn read_timeout_ms(&self) -> u64 {
        self.read_timeout_ms.load(Ordering::Relaxed)
    }
}

/// Command sent to the clipboard owner worker thread.
pub enum ClipboardCommand {
    Snapshot {
        reply: mpsc::SyncSender<AppResult<ClipboardSnapshot>>,
    },
    OfferText {
        text: String,
        offer: Arc<TextOffer>,
        reply: mpsc::SyncSender<AppResult<OwnershipToken>>,
    },
    WriteText {
        text: String,
        transient: bool,
        reply: mpsc::SyncSender<AppResult<()>>,
    },
    Restore {
        contents: ClipboardContents,
        expected: Option<OwnershipToken>,
        reply: mpsc::SyncSender<AppResult<bool>>,
    },
}

/// Handle to a running clipboard owner worker.
pub trait ClipboardWorkerHandle: Send {
    fn send(&self, command: ClipboardCommand) -> bool;

    /// Releases a worker that stopped answering without blocking the caller on `join()`.
    fn detach(self);
}

type WorkerStarter<W> = Box<dyn Fn(Arc<RetryConfig>) -> AppResult<W> + Send + Sync>;

struct ActiveWorker<W> {
    generation: u64,
    handle: W,
}

/// Clipboard client coordinating lazy worker startup and bounded snapshot reads.
pub struct ClipboardClient<W> {
    retry: Arc<RetryConfig>,
    starter: WorkerStarter<W>,
    next_generation: AtomicU64,
    worker: Mutex<Option<ActiveWorker<W>>>,
}

impl<W: ClipboardWorkerHandle> ClipboardClient<W> {
    pub fn with_worker_factory(
        open_attempts: u32,
        open_retry_interval_ms: u64,
        read_timeout_ms: u64,
        start: impl Fn() -> AppResult<W> + Send + Sync + 'static,
    ) -> Self {
        Self::with_retry_factory(
            open_attempts,
            open_retry_interval_ms,
            read_timeout_ms,
            move |_| start(),
        )
    }

    fn with_retry_factory(
        open_attempts: u32,
        open_retry_interval_ms: u64,
        read_timeout_ms: u64,
        start: impl Fn(Arc<RetryConfig>) -> AppResult<W> + Send + Sync + 'static,
    ) -> Self {
        Self {
            retry: Arc::new(RetryConfig::new(
                open_attempts,
                open_retry_interval_ms,
                read_timeout_ms,
            )),
            starter: Box::new(start),
            next_generation: AtomicU64::new(1),
            worker: Mutex::new(None),
        }
    }

    fn execute<R>(
        &self,
        timeout: Option<Duration>,
        make_command: impl FnOnce(mpsc::SyncSender<AppResult<R>>) -> ClipboardCommand,
    ) -> AppResult<R> {
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        let command = make_command(reply_tx);
        let generation = {
            let mut slot = self.worker.lock().unwrap_or_else(PoisonError::into_inner);
            if slot.is_none() {
                let handle = (self.starter)(Arc::clone(&self.retry))?;
                let generation = self.next_generation.fetch_add(1, Ordering::Relaxed);
                *slot = Some(ActiveWorker { generation, handle });
            }
            let Some(active) = slot.as_ref() else {
                unreachable!("clipboard worker slot was just populated");
            };
            let generation = active.generation;
            if !active.handle.send(command) {
                slot.take();
                return Err(AppError::injection(
                    "the clipboard owner thread is no longer running",
                ));
            }
            generation
        };

        match timeout {
            Some(limit) => match reply_rx.recv_timeout(limit) {
                Ok(result) => result,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    let hung = {
                        let mut slot = self.worker.lock().unwrap_or_else(PoisonError::into_inner);
                        if slot.as_ref().is_some_and(|w| w.generation == generation) {
                            slot.take()
                        } else {
                            None
                        }
                    };
                    if let Some(worker) = hung {
                        worker.handle.detach();
                    }
                    Err(AppError::timeout("timed out reading the Windows clipboard"))
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    self.clear_if_generation(generation);
                    Err(AppError::injection(
                        "the clipboard owner thread exited before answering",
                    ))
                }
            },
            None => reply_rx.recv().unwrap_or_else(|_| {
                self.clear_if_generation(generation);
                Err(AppError::injection(
                    "the clipboard owner thread exited before answering",
                ))
            }),
        }
    }

    fn clear_if_generation(&self, generation: u64) {
        let mut slot = self.worker.lock().unwrap_or_else(PoisonError::into_inner);
        if slot.as_ref().is_some_and(|w| w.generation == generation) {
            slot.take();
        }
    }
}

impl<W: ClipboardWorkerHandle> Clipboard for ClipboardClient<W> {
    fn snapshot(&self) -> AppResult<ClipboardSnapshot> {
        let limit = Duration::from_millis(self.retry.read_timeout_ms());
        self.execute(Some(limit), |reply| ClipboardCommand::Snapshot { reply })
    }

    fn offer_text(&self, text: &str, offer: &Arc<TextOffer>) -> AppResult<OwnershipToken> {
        let text = text.to_owned();
        let offer = Arc::clone(offer);
        self.execute(None, |reply| ClipboardCommand::OfferText {
            text,
            offer,
            reply,
        })
    }

    fn write_text(&self, text: &str, transient: bool) -> AppResult<()> {
        let text = text.to_owned();
        self.execute(None, |reply| ClipboardCommand::WriteText {
            text,
            transient,
            reply,
        })
    }

    fn restore(
        &self,
        contents: &ClipboardContents,
        expected: Option<OwnershipToken>,
    ) -> AppResult<bool> {
        let contents = contents.clone();
        self.execute(None, |reply| ClipboardCommand::Restore {
            contents,
            expected,
            reply,
        })
    }

    fn set_open_retry(&self, attempts: u32, interval_ms: u64) {
        self.retry.set(attempts, interval_ms);
    }

    fn set_read_timeout(&self, timeout_ms: u64) {
        self.retry.set_read_timeout(timeout_ms);
    }
}

/// Windows system clipboard supporting delayed rendering and safe format restoration.
#[cfg(target_os = "windows")]
pub type SystemClipboard = ClipboardClient<crate::clipboard_owner::ClipboardWorker>;

#[cfg(target_os = "windows")]
impl Default for SystemClipboard {
    fn default() -> Self {
        let read_timeout_ms = PlatformConfig::bundled()
            .expect("bundled Windows configuration is valid")
            .insertion
            .clipboard_read_timeout_ms;
        Self::with_read_timeout(1, 0, read_timeout_ms)
    }
}

#[cfg(target_os = "windows")]
impl SystemClipboard {
    pub fn new(open_attempts: u32, open_retry_interval_ms: u64) -> Self {
        let read_timeout_ms = PlatformConfig::bundled()
            .expect("bundled Windows configuration is valid")
            .insertion
            .clipboard_read_timeout_ms;
        Self::with_read_timeout(open_attempts, open_retry_interval_ms, read_timeout_ms)
    }

    pub fn with_read_timeout(
        open_attempts: u32,
        open_retry_interval_ms: u64,
        read_timeout_ms: u64,
    ) -> Self {
        Self::with_retry_factory(
            open_attempts,
            open_retry_interval_ms,
            read_timeout_ms,
            crate::clipboard_owner::ClipboardWorker::start,
        )
    }
}
