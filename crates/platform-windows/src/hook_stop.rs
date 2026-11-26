//! Shutdown helper for the Windows low-level hook watcher thread, compiled on every OS so the
//! single-quit-and-join contract is verified by unit tests without Win32 hooks.

use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub(crate) fn stop_hook_thread(
    stop: &AtomicBool,
    thread: JoinHandle<()>,
    post_quit: impl FnOnce(),
) {
    stop.store(true, Ordering::Release);
    post_quit();
    let _ = thread.join();
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::{Arc, mpsc};
    use std::thread;
    use std::time::Duration;

    use super::stop_hook_thread;

    #[test]
    fn stop_hook_thread_posts_quit_once_and_joins_without_spinning() {
        let stop = AtomicBool::new(false);
        let (wake_tx, wake_rx) = mpsc::channel();
        let (woken_tx, woken_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let finished = Arc::new(AtomicBool::new(false));
        let thread_finished = Arc::clone(&finished);

        let worker = thread::spawn(move || {
            let _ = wake_rx.recv();
            let _ = woken_tx.send(());
            let _ = release_rx.recv();
            thread_finished.store(true, Ordering::Release);
        });

        let releaser = thread::spawn(move || {
            let _ = woken_rx.recv();
            thread::sleep(Duration::from_millis(2));
            let _ = release_tx.send(());
        });

        let quit_posts = AtomicUsize::new(0);
        let saw_stop_flag = AtomicBool::new(false);
        stop_hook_thread(&stop, worker, || {
            saw_stop_flag.store(stop.load(Ordering::Acquire), Ordering::Release);
            quit_posts.fetch_add(1, Ordering::SeqCst);
            let _ = wake_tx.send(());
        });

        releaser.join().unwrap();
        assert!(stop.load(Ordering::Acquire));
        assert!(saw_stop_flag.load(Ordering::Acquire));
        assert_eq!(quit_posts.load(Ordering::SeqCst), 1);
        assert!(finished.load(Ordering::Acquire));
    }
}
