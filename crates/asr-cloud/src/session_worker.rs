//! Single-thread async worker driving a live streaming WebSocket session.

use std::sync::mpsc as std_mpsc;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use dictation_types::{AppError, AppResult, CancelToken, SecretString};
use futures_util::{SinkExt, StreamExt};
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::error::Error as WsError;
use tokio_tungstenite::tungstenite::protocol::Message;

use crate::config::CloudAsrConfig;
use crate::protocol::{CloseOutcome, ConnectionPlan, ServerEvent, StreamProtocol};
use crate::transport::{WsStream, connect_websocket, map_ws_error};

pub(crate) struct SharedState {
    pub protocol: Box<dyn StreamProtocol>,
    pub error: Option<AppError>,
}

impl SharedState {
    pub(crate) fn new(protocol: Box<dyn StreamProtocol>) -> Self {
        Self {
            protocol,
            error: None,
        }
    }
}

pub(crate) enum SessionCommand {
    Audio(Vec<u8>),
    Finish {
        trailing_silence_chunks: Vec<Vec<u8>>,
        has_audio: bool,
        reply_tx: std_mpsc::SyncSender<AppResult<()>>,
    },
    Cancel,
}

pub(crate) struct WorkerParams {
    pub plan: ConnectionPlan,
    pub config: CloudAsrConfig,
    pub secret: SecretString,
    pub cancel: CancelToken,
    pub shared: Arc<Mutex<SharedState>>,
    pub cmd_rx: mpsc::UnboundedReceiver<SessionCommand>,
    pub ready_tx: std_mpsc::SyncSender<AppResult<()>>,
}

pub(crate) fn lock_shared(shared: &Mutex<SharedState>) -> MutexGuard<'_, SharedState> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

fn record_error(shared: &Mutex<SharedState>, err: AppError) {
    let mut state = lock_shared(shared);
    if state.error.is_none() {
        state.error = Some(err);
    }
}

pub(crate) fn run_worker(params: WorkerParams) {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(err) => {
            let _ = params.ready_tx.send(Err(AppError::internal(format!(
                "could not start async runtime for cloud recognition: {err}"
            ))));
            return;
        }
    };
    runtime.block_on(run_session_loop(params));
}

async fn run_session_loop(params: WorkerParams) {
    let WorkerParams {
        plan,
        config,
        secret,
        cancel,
        shared,
        mut cmd_rx,
        ready_tx,
    } = params;

    let (cancel_tx, mut cancel_rx) = oneshot::channel::<()>();
    let _watch = cancel.on_cancel(move || {
        let _ = cancel_tx.send(());
    });

    if cancel.is_cancelled() {
        let _ = ready_tx.send(Err(AppError::cancelled(
            "cloud recognition was stopped before connecting",
        )));
        return;
    }

    let connect_deadline = Instant::now() + config.connect_timeout();
    let mut ws = match connect_websocket(
        &plan.url,
        &secret,
        plan.auth_scheme,
        config.connect_timeout(),
        &mut cancel_rx,
    )
    .await
    {
        Ok(ws) => ws,
        Err(err) => {
            let _ = ready_tx.send(Err(err));
            return;
        }
    };

    if let Some(start_message) = plan.start_message {
        let send_start = send_or_read_server_error(&mut ws, start_message, &shared, false);
        let start_outcome = tokio::select! {
            biased;
            _ = &mut cancel_rx => Err(AppError::cancelled("cloud recognition connection was stopped")),
            _ = tokio::time::sleep_until(connect_deadline) => {
                Err(AppError::timeout("timed out sending start request to remote recognition service"))
            }
            outcome = send_start => outcome,
        };
        if let Err(err) = start_outcome {
            let _ = ws.close(None).await;
            let _ = ready_tx.send(Err(err));
            return;
        }
    }

    if plan.wait_for_ready
        && let Err(err) = wait_until_ready(&mut ws, &shared, connect_deadline, &mut cancel_rx).await
    {
        let _ = ws.close(None).await;
        let _ = ready_tx.send(Err(err));
        return;
    }

    if ready_tx.send(Ok(())).is_err() {
        let _ = ws.close(None).await;
        return;
    }

    let keepalive_interval = config.keepalive_interval();
    let keepalive = tokio::time::sleep(keepalive_interval);
    tokio::pin!(keepalive);

    let finish_request = loop {
        tokio::select! {
            biased;
            _ = &mut cancel_rx => {
                record_error(&shared, AppError::cancelled("the recognition was stopped"));
                let _ = ws.close(None).await;
                return;
            }
            incoming = ws.next() => {
                match handle_incoming(&mut ws, &shared, incoming, false).await {
                    IncomingOutcome::Continue => {}
                    IncomingOutcome::StreamFinished => {
                        let _ = ws.close(None).await;
                        return;
                    }
                    IncomingOutcome::Failed(err) => {
                        record_error(&shared, err);
                        let _ = ws.close(None).await;
                        return;
                    }
                }
            }
            command = cmd_rx.recv() => {
                match command {
                    Some(SessionCommand::Audio(bytes)) => {
                        if bytes.is_empty() {
                            continue;
                        }
                        let frame = lock_shared(&shared).protocol.encode_audio_frame(bytes);
                        if let Err(err) =
                            send_or_read_server_error(&mut ws, frame, &shared, false).await
                        {
                            record_error(&shared, err);
                            let _ = ws.close(None).await;
                            return;
                        }
                        keepalive.as_mut().reset(Instant::now() + keepalive_interval);
                    }
                    Some(SessionCommand::Finish {
                        trailing_silence_chunks,
                        has_audio,
                        reply_tx,
                    }) => {
                        break (trailing_silence_chunks, has_audio, reply_tx);
                    }
                    Some(SessionCommand::Cancel) | None => {
                        let _ = ws.close(None).await;
                        return;
                    }
                }
            }
            _ = &mut keepalive => {
                let maybe_msg = lock_shared(&shared).protocol.keepalive_message();
                if let Some(msg) = maybe_msg
                    && let Err(err) =
                        send_or_read_server_error(&mut ws, msg, &shared, false).await
                {
                    record_error(&shared, err);
                    let _ = ws.close(None).await;
                    return;
                }
                keepalive.as_mut().reset(Instant::now() + keepalive_interval);
            }
        }
    };

    let (trailing_silence_chunks, has_audio, reply_tx) = finish_request;
    let finish_result = finalize_stream(
        &mut ws,
        &shared,
        &cancel,
        &mut cancel_rx,
        trailing_silence_chunks,
        has_audio,
        config.finalize_timeout(),
    )
    .await;
    if let Err(err) = &finish_result {
        record_error(&shared, err.clone());
    }
    let _ = ws.close(None).await;
    let _ = reply_tx.send(finish_result);
}

async fn wait_until_ready(
    ws: &mut WsStream,
    shared: &Mutex<SharedState>,
    deadline: Instant,
    cancel_rx: &mut oneshot::Receiver<()>,
) -> AppResult<()> {
    while !lock_shared(shared).protocol.is_ready() {
        tokio::select! {
            biased;
            _ = &mut *cancel_rx => {
                return Err(AppError::cancelled("cloud recognition connection was stopped"));
            }
            _ = tokio::time::sleep_until(deadline) => {
                return Err(AppError::timeout(
                    "timed out waiting for remote recognition session to start",
                ));
            }
            incoming = ws.next() => {
                match handle_incoming(ws, shared, incoming, false).await {
                    IncomingOutcome::Continue => {}
                    IncomingOutcome::StreamFinished => {
                        return Err(AppError::network(
                            "remote recognition stream ended before starting",
                        ));
                    }
                    IncomingOutcome::Failed(err) => return Err(err),
                }
            }
        }
    }
    Ok(())
}

async fn finalize_stream(
    ws: &mut WsStream,
    shared: &Mutex<SharedState>,
    cancel: &CancelToken,
    cancel_rx: &mut oneshot::Receiver<()>,
    trailing_silence_chunks: Vec<Vec<u8>>,
    has_audio: bool,
    finalize_timeout: Duration,
) -> AppResult<()> {
    if cancel.is_cancelled() {
        return Err(AppError::cancelled("the recognition was stopped"));
    }
    if let Some(err) = lock_shared(shared).error.clone() {
        return Err(err);
    }
    if !has_audio {
        return Ok(());
    }

    for chunk in trailing_silence_chunks {
        if chunk.is_empty() {
            continue;
        }
        let frame = lock_shared(shared).protocol.encode_audio_frame(chunk);
        let send_fut = send_or_read_server_error(ws, frame, shared, false);
        tokio::select! {
            biased;
            _ = &mut *cancel_rx => {
                return Err(AppError::cancelled("the recognition was stopped"));
            }
            outcome = send_fut => outcome?,
        }
    }

    let finalize_msg = lock_shared(shared).protocol.begin_finalize()?;

    let send_finalize = send_or_read_server_error(ws, finalize_msg, shared, true);
    tokio::select! {
        biased;
        _ = &mut *cancel_rx => {
            return Err(AppError::cancelled("the recognition was stopped"));
        }
        outcome = send_finalize => outcome?,
    }

    let deadline = Instant::now() + finalize_timeout;

    loop {
        tokio::select! {
            biased;
            _ = &mut *cancel_rx => {
                return Err(AppError::cancelled("the recognition was stopped"));
            }
            _ = tokio::time::sleep_until(deadline) => {
                if lock_shared(shared).protocol.is_finalized() {
                    return Ok(());
                }
                return Err(AppError::timeout(
                    "timed out waiting for remote recognition to finalize",
                ));
            }
            incoming = ws.next() => {
                match handle_incoming(ws, shared, incoming, true).await {
                    IncomingOutcome::Continue => {}
                    IncomingOutcome::StreamFinished => return Ok(()),
                    IncomingOutcome::Failed(err) => {
                        if lock_shared(shared).protocol.is_finalized() {
                            return Ok(());
                        }
                        return Err(err);
                    }
                }
            }
        }
    }
}

enum IncomingOutcome {
    Continue,
    StreamFinished,
    Failed(AppError),
}

async fn handle_incoming(
    ws: &mut WsStream,
    shared: &Mutex<SharedState>,
    incoming: Option<Result<Message, WsError>>,
    finalizing: bool,
) -> IncomingOutcome {
    match incoming {
        Some(Ok(Message::Text(text))) => {
            let event = lock_shared(shared).protocol.handle_text(text.as_str());
            match event {
                Ok(ServerEvent::Continue) => IncomingOutcome::Continue,
                Ok(ServerEvent::SendAndContinue(msg)) => {
                    if let Err(err) = ws.send(msg).await {
                        if finalizing && lock_shared(shared).protocol.is_finalized() {
                            return IncomingOutcome::StreamFinished;
                        }
                        return IncomingOutcome::Failed(map_ws_error(err));
                    }
                    IncomingOutcome::Continue
                }
                Ok(ServerEvent::Finished) => IncomingOutcome::StreamFinished,
                Ok(ServerEvent::Error(err)) | Err(err) => IncomingOutcome::Failed(err),
            }
        }
        Some(Ok(Message::Ping(payload))) => {
            let _ = ws.send(Message::Pong(payload)).await;
            IncomingOutcome::Continue
        }
        Some(Ok(Message::Pong(_) | Message::Binary(_) | Message::Frame(_))) => {
            IncomingOutcome::Continue
        }
        Some(Ok(Message::Close(frame))) => {
            match lock_shared(shared)
                .protocol
                .handle_close(frame.as_ref(), finalizing)
            {
                CloseOutcome::Finished => IncomingOutcome::StreamFinished,
                CloseOutcome::Error(err) => IncomingOutcome::Failed(err),
            }
        }
        None => match lock_shared(shared).protocol.handle_close(None, finalizing) {
            CloseOutcome::Finished => IncomingOutcome::StreamFinished,
            CloseOutcome::Error(err) => IncomingOutcome::Failed(err),
        },
        Some(Err(err)) => IncomingOutcome::Failed(map_ws_error(err)),
    }
}

/// Sends a message; if writing fails because the server closed right after emitting an error
/// frame (such as an authentication failure or protocol close reason), drains pending frames so
/// the server's error is returned instead of a generic write error.
async fn send_or_read_server_error(
    ws: &mut WsStream,
    message: Message,
    shared: &Mutex<SharedState>,
    finalizing: bool,
) -> AppResult<()> {
    match ws.send(message).await {
        Ok(()) => Ok(()),
        Err(send_err) => {
            while let Some(incoming) = ws.next().await {
                match incoming {
                    Ok(Message::Text(text)) => {
                        match lock_shared(shared).protocol.handle_text(text.as_str()) {
                            Ok(ServerEvent::Error(server_err)) | Err(server_err) => {
                                return Err(server_err);
                            }
                            Ok(
                                ServerEvent::Continue
                                | ServerEvent::SendAndContinue(_)
                                | ServerEvent::Finished,
                            ) => {}
                        }
                    }
                    Ok(Message::Close(frame)) => {
                        if let CloseOutcome::Error(err) = lock_shared(shared)
                            .protocol
                            .handle_close(frame.as_ref(), finalizing)
                        {
                            return Err(err);
                        }
                        break;
                    }
                    Err(_) => break,
                    Ok(_) => {}
                }
            }
            if let Some(existing) = lock_shared(shared).error.clone() {
                return Err(existing);
            }
            Err(map_ws_error(send_err))
        }
    }
}
