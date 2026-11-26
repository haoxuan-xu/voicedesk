//! Multithreaded tests for Windows clipboard snapshot read timeouts and fallback copy contention
//! while a hung snapshot thread still holds the OS clipboard lock open.

mod insertion_support;

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use dictation_api::TextInjector;
use dictation_types::{AppError, ErrorKind, InsertMethod, PasteShortcut};
use insertion_support::{Fake, tuning};
use platform_windows::clipboard::{ClipboardClient, ClipboardCommand, ClipboardWorkerHandle};
use platform_windows::{ClipboardContents, ClipboardSnapshot, Inserter, OwnershipToken};

#[derive(Clone)]
struct SharedClipboardLock(Arc<AtomicBool>);

struct ClipboardLockHold(Arc<AtomicBool>);

impl SharedClipboardLock {
    fn new() -> Self {
        Self(Arc::new(AtomicBool::new(false)))
    }

    fn try_open(&self) -> Option<ClipboardLockHold> {
        self.0
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| ClipboardLockHold(Arc::clone(&self.0)))
    }
}

impl Drop for ClipboardLockHold {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

struct BlockingWorker {
    tx: Option<mpsc::Sender<ClipboardCommand>>,
    detached: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl ClipboardWorkerHandle for BlockingWorker {
    fn send(&self, command: ClipboardCommand) -> bool {
        self.tx.as_ref().is_some_and(|tx| tx.send(command).is_ok())
    }

    fn detach(mut self) {
        self.detached.store(true, Ordering::Release);
        self.tx.take();
        drop(self.thread.take());
    }
}

impl Drop for BlockingWorker {
    fn drop(&mut self) {
        self.tx.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct HungClipboardHarness {
    clipboard: ClipboardClient<BlockingWorker>,
    starts: Arc<AtomicUsize>,
    first_detached: Arc<AtomicBool>,
    write_contentions: Arc<AtomicUsize>,
    written: Arc<Mutex<Vec<(String, bool)>>>,
    release_hang_tx: mpsc::Sender<()>,
}

fn hung_clipboard_harness(read_timeout_ms: u64) -> HungClipboardHarness {
    let starts = Arc::new(AtomicUsize::new(0));
    let first_detached = Arc::new(AtomicBool::new(false));
    let write_contentions = Arc::new(AtomicUsize::new(0));
    let written = Arc::new(Mutex::new(Vec::<(String, bool)>::new()));
    let os_lock = SharedClipboardLock::new();
    let (release_hang_tx, release_hang_rx) = mpsc::channel::<()>();
    let release_hang_rx = Arc::new(Mutex::new(Some(release_hang_rx)));

    let starts_ref = Arc::clone(&starts);
    let detached_ref = Arc::clone(&first_detached);
    let contentions_ref = Arc::clone(&write_contentions);
    let written_ref = Arc::clone(&written);
    let release_ref = Arc::clone(&release_hang_rx);

    let clipboard = ClipboardClient::with_worker_factory(1, 0, read_timeout_ms, move || {
        let index = starts_ref.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = mpsc::channel::<ClipboardCommand>();
        let written_worker = Arc::clone(&written_ref);
        let contentions_worker = Arc::clone(&contentions_ref);
        let lock_worker = os_lock.clone();
        let hang_gate = if index == 0 {
            release_ref.lock().unwrap().take()
        } else {
            None
        };
        let thread = thread::spawn(move || {
            while let Ok(command) = rx.recv() {
                match command {
                    ClipboardCommand::Snapshot { reply } => {
                        let Some(_lock_hold) = lock_worker.try_open() else {
                            let _ = reply.send(Err(AppError::injection(
                                "could not open the Windows clipboard",
                            )));
                            continue;
                        };
                        if let Some(gate) = hang_gate.as_ref() {
                            let _ = gate.recv_timeout(Duration::from_secs(2));
                        }
                        let _ = reply.send(Ok(ClipboardSnapshot::Contents(
                            ClipboardContents::default(),
                        )));
                    }
                    ClipboardCommand::WriteText {
                        text,
                        transient,
                        reply,
                    } => {
                        let Some(_lock_hold) = lock_worker.try_open() else {
                            contentions_worker.fetch_add(1, Ordering::SeqCst);
                            let _ = reply.send(Err(AppError::injection(
                                "could not open the Windows clipboard (error 5)",
                            )));
                            continue;
                        };
                        written_worker.lock().unwrap().push((text, transient));
                        let _ = reply.send(Ok(()));
                    }
                    ClipboardCommand::OfferText { reply, .. } => {
                        let _ = reply.send(Ok(OwnershipToken(1)));
                    }
                    ClipboardCommand::Restore { reply, .. } => {
                        let _ = reply.send(Ok(true));
                    }
                }
            }
        });
        Ok(BlockingWorker {
            tx: Some(tx),
            detached: if index == 0 {
                Arc::clone(&detached_ref)
            } else {
                Arc::new(AtomicBool::new(false))
            },
            thread: Some(thread),
        })
    });

    HungClipboardHarness {
        clipboard,
        starts,
        first_detached,
        write_contentions,
        written,
        release_hang_tx,
    }
}

#[test]
fn hung_clipboard_snapshot_timeout_fails_copy_when_clipboard_stays_locked() {
    let harness = hung_clipboard_harness(50);
    let fake = Fake::default();
    let mut cfg = tuning(1, 50, 1);
    cfg.clipboard_open_attempts = 1;
    cfg.clipboard_open_retry_interval_ms = 5;
    cfg.clipboard_read_timeout_ms = 50;
    cfg.clipboard_timeout_copy_wait_ms = 90;
    let inserter = Inserter::with_parts(
        harness.clipboard,
        fake.clone(),
        fake.clone(),
        cfg,
        PasteShortcut::Standard,
    );

    let started = Instant::now();
    let err = inserter
        .insert(
            "must surface error",
            InsertMethod::PasteWithClipboardRestore,
        )
        .unwrap_err();
    let elapsed = started.elapsed();

    let _ = harness.release_hang_tx.send(());

    assert_eq!(err.kind, ErrorKind::TextInjection);
    assert!(
        err.message.contains("timed out") && err.message.contains("could not open"),
        "{}",
        err.message
    );
    assert!(
        elapsed >= Duration::from_millis(130),
        "must wait through snapshot timeout and configured copy wait, only elapsed {elapsed:?}"
    );
    assert!(elapsed < Duration::from_millis(1500), "elapsed {elapsed:?}");
    assert!(harness.first_detached.load(Ordering::Acquire));
    assert_eq!(harness.starts.load(Ordering::SeqCst), 2);
    assert!(harness.write_contentions.load(Ordering::SeqCst) >= 2);
    assert!(harness.written.lock().unwrap().is_empty());
    assert!(fake.paste_shortcuts().is_empty());
}

#[test]
fn hung_clipboard_snapshot_timeout_copies_when_lock_releases_within_wait_limit() {
    let harness = hung_clipboard_harness(50);
    let fake = Fake::default();
    let mut cfg = tuning(1, 50, 1);
    cfg.clipboard_open_attempts = 1;
    cfg.clipboard_open_retry_interval_ms = 5;
    cfg.clipboard_read_timeout_ms = 50;
    cfg.clipboard_timeout_copy_wait_ms = 1000;
    let inserter = Inserter::with_parts(
        harness.clipboard,
        fake.clone(),
        fake.clone(),
        cfg,
        PasteShortcut::Standard,
    );

    let release_tx = harness.release_hang_tx;
    let first_detached_ref = Arc::clone(&harness.first_detached);
    let contentions_ref = Arc::clone(&harness.write_contentions);
    let releaser = thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_millis(1500);
        while Instant::now() < deadline {
            if first_detached_ref.load(Ordering::Acquire)
                && contentions_ref.load(Ordering::SeqCst) >= 1
            {
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        let _ = release_tx.send(());
    });

    let started = Instant::now();
    let outcome = inserter
        .insert(
            "recovered after lock release",
            InsertMethod::PasteWithClipboardRestore,
        )
        .unwrap();
    let elapsed = started.elapsed();
    releaser.join().unwrap();

    assert!(elapsed < Duration::from_millis(2000), "elapsed {elapsed:?}");
    assert!(harness.first_detached.load(Ordering::Acquire));
    assert_eq!(harness.starts.load(Ordering::SeqCst), 2);
    assert!(
        harness.write_contentions.load(Ordering::SeqCst) >= 1,
        "copy fallback must have collided with the held clipboard lock before succeeding"
    );
    assert_eq!(outcome.method_used, InsertMethod::CopyOnly);
    assert!(outcome.fallback_to_clipboard);
    assert!(!outcome.clipboard_restored);
    assert_eq!(outcome.paste_read, None);
    assert!(fake.paste_shortcuts().is_empty());
    assert_eq!(
        *harness.written.lock().unwrap(),
        vec![("recovered after lock release".to_owned(), false)]
    );
}
