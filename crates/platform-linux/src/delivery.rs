//! Delivers notices to a listener on a dedicated thread, one at a time and in order,
//! so neither the event watcher nor a caller ever runs the listener directly.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::{self, JoinHandle};

use dictation_types::{AppError, AppResult};

pub(crate) type Listener<N> = Box<dyn FnMut(N) + Send>;

pub(crate) enum Message<N> {
    Notice(N),
    Replace(Listener<N>),
}

pub(crate) struct Delivery {
    thread: JoinHandle<()>,
}

impl Delivery {
    pub(crate) fn start<N: Send + 'static>(
        name: &str,
        listener: Listener<N>,
    ) -> AppResult<(Self, Sender<Message<N>>)> {
        let (sender, receiver) = channel();
        let thread = thread::Builder::new()
            .name(name.to_owned())
            .spawn(move || deliver(listener, &receiver))
            .map_err(|err| {
                AppError::hotkey(format!("could not start delivering shortcuts: {err}"))
            })?;
        Ok((Self { thread }, sender))
    }

    /// Waits for queued notices to finish once all senders are dropped. When called from inside
    /// the listener itself it cannot join its own thread; remaining notices are delivered after
    /// the listener returns.
    pub(crate) fn finish(self) {
        if self.thread.thread().id() != thread::current().id() {
            let _ = self.thread.join();
        }
    }
}

fn deliver<N>(mut listener: Listener<N>, receiver: &Receiver<Message<N>>) {
    while let Ok(message) = receiver.recv() {
        match message {
            Message::Replace(next) => listener = next,
            Message::Notice(notice) => {
                let _ = catch_unwind(AssertUnwindSafe(|| listener(notice)));
            }
        }
    }
}
