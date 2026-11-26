//! Dedicated single-thread Tokio worker driving async HTTP requests from synchronous callers.

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::mpsc as std_mpsc;
use std::thread;

use dictation_types::{AppError, AppResult};
use tokio::sync::mpsc;

type Task = Pin<Box<dyn Future<Output = ()> + Send + 'static>>;

pub(crate) struct AsyncRuntime {
    tx: Option<mpsc::UnboundedSender<Task>>,
    thread: Option<thread::JoinHandle<()>>,
}

impl fmt::Debug for AsyncRuntime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AsyncRuntime").finish_non_exhaustive()
    }
}

impl AsyncRuntime {
    pub(crate) fn start() -> AppResult<Self> {
        let (tx, mut rx) = mpsc::unbounded_channel::<Task>();
        let (ready_tx, ready_rx) = std_mpsc::sync_channel::<AppResult<()>>(1);
        let thread = thread::Builder::new()
            .name("llm-cloud-http".to_owned())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(err) => {
                        let _ = ready_tx.send(Err(AppError::network(format!(
                            "failed to start cloud LLM HTTP worker: {err}"
                        ))));
                        return;
                    }
                };
                if ready_tx.send(Ok(())).is_err() {
                    return;
                }
                runtime.block_on(async move {
                    while let Some(task) = rx.recv().await {
                        tokio::spawn(task);
                    }
                });
            })
            .map_err(|err| {
                AppError::network(format!("failed to start cloud LLM HTTP worker: {err}"))
            })?;

        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Self {
                tx: Some(tx),
                thread: Some(thread),
            }),
            Ok(Err(err)) => {
                let _ = thread.join();
                Err(err)
            }
            Err(_) => {
                let _ = thread.join();
                Err(AppError::network(
                    "failed to start cloud LLM HTTP worker: worker stopped",
                ))
            }
        }
    }

    pub(crate) fn spawn(&self, fut: impl Future<Output = ()> + Send + 'static) -> AppResult<()> {
        self.tx
            .as_ref()
            .ok_or_else(|| AppError::network("cloud LLM HTTP worker stopped"))?
            .send(Box::pin(fut))
            .map_err(|_| AppError::network("cloud LLM HTTP worker stopped"))
    }
}

impl Drop for AsyncRuntime {
    fn drop(&mut self) {
        self.tx.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
