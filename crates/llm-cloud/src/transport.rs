//! HTTP transport, proxy handling, retry backoff, and cancellable response streaming.

use std::sync::mpsc as std_mpsc;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use dictation_types::{AppError, AppResult, CancelToken, CancelWatch, SecretString};
use reqwest::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue, RETRY_AFTER};
use reqwest::{Client, ClientBuilder, Response, StatusCode};
use tokio::sync::{mpsc, watch};

use crate::config::CloudLlmConfig;
use crate::errors::map_http_error;
use crate::http_worker::AsyncRuntime;
use crate::model_facts::is_loopback_endpoint;

type ChunkReply = std_mpsc::SyncSender<AppResult<Option<Vec<u8>>>>;

#[derive(Debug, Clone)]
pub(crate) struct HttpTransport {
    client: Client,
    direct_client: Arc<Mutex<Option<Client>>>,
    runtime: Arc<AsyncRuntime>,
    config: CloudLlmConfig,
}

pub(crate) enum EstablishedResponse {
    FullBody(Vec<u8>),
    Stream(ByteStream),
}

pub(crate) enum ProbeHttpOutcome {
    Response { status: StatusCode, body: Vec<u8> },
    Error(AppError),
}

pub(crate) struct ByteStream {
    pull_tx: mpsc::UnboundedSender<ChunkReply>,
    cancel_tx: watch::Sender<bool>,
    _cancel_watch: CancelWatch,
    finished: bool,
    _runtime: Arc<AsyncRuntime>,
}

impl Drop for ByteStream {
    fn drop(&mut self) {
        let _ = self.cancel_tx.send(true);
    }
}

impl ByteStream {
    pub(crate) fn next_chunk(&mut self) -> AppResult<Option<Vec<u8>>> {
        if self.finished {
            return Ok(None);
        }
        let (reply_tx, reply_rx) = std_mpsc::sync_channel(1);
        if self.pull_tx.send(reply_tx).is_err() {
            self.finished = true;
            return Ok(None);
        }
        match reply_rx.recv() {
            Ok(Ok(Some(bytes))) => Ok(Some(bytes)),
            Ok(Ok(None)) => {
                self.finished = true;
                Ok(None)
            }
            Ok(Err(err)) => {
                self.finished = true;
                Err(err)
            }
            Err(_) => {
                self.finished = true;
                Err(AppError::network(
                    "cloud LLM HTTP worker stopped while reading response",
                ))
            }
        }
    }
}

impl HttpTransport {
    pub(crate) fn new(config: CloudLlmConfig) -> AppResult<Self> {
        let client = build_client(&config, |builder| builder)?;
        let runtime = Arc::new(AsyncRuntime::start()?);
        Ok(Self {
            client,
            direct_client: Arc::new(Mutex::new(None)),
            runtime,
            config,
        })
    }

    /// Sends a JSON POST request with optional bearer authentication, retrying retryable
    /// pre-response failures according to `CloudLlmConfig`, and returning either the full body or
    /// a pull-based byte stream once HTTP 2xx is established.
    pub(crate) fn post_json(
        &self,
        endpoint: &str,
        credential: Option<&SecretString>,
        body: Vec<u8>,
        streaming: bool,
        cancel: &CancelToken,
    ) -> AppResult<EstablishedResponse> {
        if cancel.is_cancelled() {
            return Err(AppError::cancelled("cloud LLM request was cancelled"));
        }
        let auth_header = credential.map(build_bearer_header).transpose()?;
        let client = self.client_for(endpoint)?;
        let endpoint = endpoint.to_owned();
        let config = self.config.clone();

        let (cancel_tx, cancel_rx) = watch::channel(cancel.is_cancelled());
        let cancel_tx_for_watch = cancel_tx.clone();
        let cancel_watch = cancel.on_cancel(move || {
            let _ = cancel_tx_for_watch.send(true);
        });

        let (ready_tx, ready_rx) = std_mpsc::sync_channel::<AppResult<ReadyOutcome>>(1);
        self.runtime.spawn(drive_post(
            client,
            endpoint,
            auth_header,
            body,
            streaming,
            config,
            cancel_rx,
            ready_tx,
        ))?;

        match ready_rx.recv() {
            Ok(Ok(ReadyOutcome::FullBody(bytes))) => Ok(EstablishedResponse::FullBody(bytes)),
            Ok(Ok(ReadyOutcome::Stream(pull_tx))) => Ok(EstablishedResponse::Stream(ByteStream {
                pull_tx,
                cancel_tx,
                _cancel_watch: cancel_watch,
                finished: false,
                _runtime: Arc::clone(&self.runtime),
            })),
            Ok(Err(err)) => Err(err),
            Err(_) => {
                if cancel.is_cancelled() {
                    Err(AppError::cancelled("cloud LLM request was cancelled"))
                } else {
                    Err(AppError::network(
                        "cloud LLM HTTP worker stopped before response arrived",
                    ))
                }
            }
        }
    }

    /// Sends a single non-streaming JSON POST request without retries and returns the raw HTTP
    /// status and body so connectivity probes can classify failures accurately.
    pub(crate) fn probe_json(
        &self,
        endpoint: &str,
        credential: Option<&SecretString>,
        body: Vec<u8>,
        cancel: &CancelToken,
    ) -> ProbeHttpOutcome {
        if cancel.is_cancelled() {
            return ProbeHttpOutcome::Error(AppError::cancelled("cloud LLM probe was cancelled"));
        }
        let auth_header = match credential.map(build_bearer_header).transpose() {
            Ok(header) => header,
            Err(err) => return ProbeHttpOutcome::Error(err),
        };
        let client = match self.client_for(endpoint) {
            Ok(client) => client,
            Err(err) => return ProbeHttpOutcome::Error(err),
        };
        let endpoint = endpoint.to_owned();

        let (cancel_tx, cancel_rx) = watch::channel(cancel.is_cancelled());
        let cancel_tx_for_watch = cancel_tx.clone();
        let _cancel_watch = cancel.on_cancel(move || {
            let _ = cancel_tx_for_watch.send(true);
        });

        let (reply_tx, reply_rx) = std_mpsc::sync_channel::<ProbeHttpOutcome>(1);
        let probe_timeout = self.config.probe_timeout();
        if let Err(err) = self.runtime.spawn(drive_probe(
            client,
            endpoint,
            auth_header,
            body,
            probe_timeout,
            cancel_rx,
            reply_tx,
        )) {
            return ProbeHttpOutcome::Error(err);
        }

        match reply_rx.recv() {
            Ok(outcome) => outcome,
            Err(_) => {
                if cancel.is_cancelled() {
                    ProbeHttpOutcome::Error(AppError::cancelled("cloud LLM probe was cancelled"))
                } else {
                    ProbeHttpOutcome::Error(AppError::network(
                        "cloud LLM HTTP worker stopped before probe response arrived",
                    ))
                }
            }
        }
    }

    fn client_for(&self, endpoint: &str) -> AppResult<Client> {
        if is_loopback_endpoint(endpoint) {
            let mut cached = self
                .direct_client
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if let Some(client) = cached.as_ref() {
                return Ok(client.clone());
            }
            let client = build_client(&self.config, ClientBuilder::no_proxy)?;
            *cached = Some(client.clone());
            Ok(client)
        } else {
            Ok(self.client.clone())
        }
    }
}

enum ReadyOutcome {
    FullBody(Vec<u8>),
    Stream(mpsc::UnboundedSender<ChunkReply>),
}

async fn drive_probe(
    client: Client,
    endpoint: String,
    auth_header: Option<HeaderValue>,
    body: Vec<u8>,
    probe_timeout: Duration,
    mut cancel_rx: watch::Receiver<bool>,
    reply_tx: std_mpsc::SyncSender<ProbeHttpOutcome>,
) {
    if *cancel_rx.borrow() {
        let _ = reply_tx.send(ProbeHttpOutcome::Error(AppError::cancelled(
            "cloud LLM probe was cancelled",
        )));
        return;
    }

    let mut request = client
        .post(&endpoint)
        .header(CONTENT_TYPE, HeaderValue::from_static("application/json"))
        .header(ACCEPT, HeaderValue::from_static("application/json"))
        .body(body);
    if let Some(auth) = auth_header {
        request = request.header(AUTHORIZATION, auth);
    }

    let outcome = tokio::time::timeout(probe_timeout, async {
        let response = send_once(request, &mut cancel_rx).await?;
        let status = response.status();
        let bytes = read_full_body(response, &mut cancel_rx).await?;
        Ok::<(StatusCode, Vec<u8>), AppError>((status, bytes))
    })
    .await;

    match outcome {
        Ok(Ok((status, bytes))) => {
            let _ = reply_tx.send(ProbeHttpOutcome::Response {
                status,
                body: bytes,
            });
        }
        Ok(Err(err)) => {
            let _ = reply_tx.send(ProbeHttpOutcome::Error(err));
        }
        Err(_) => {
            let _ = reply_tx.send(ProbeHttpOutcome::Error(AppError::timeout(
                "cloud LLM probe timed out",
            )));
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn drive_post(
    client: Client,
    endpoint: String,
    auth_header: Option<HeaderValue>,
    body: Vec<u8>,
    streaming: bool,
    config: CloudLlmConfig,
    mut cancel_rx: watch::Receiver<bool>,
    ready_tx: std_mpsc::SyncSender<AppResult<ReadyOutcome>>,
) {
    let accept = if streaming {
        HeaderValue::from_static("text/event-stream")
    } else {
        HeaderValue::from_static("application/json")
    };

    let mut attempt = 0u32;
    loop {
        if *cancel_rx.borrow() {
            let _ = ready_tx.send(Err(AppError::cancelled("cloud LLM request was cancelled")));
            return;
        }

        let mut request = client
            .post(&endpoint)
            .header(CONTENT_TYPE, HeaderValue::from_static("application/json"))
            .header(ACCEPT, accept.clone())
            .body(body.clone());
        if let Some(auth) = auth_header.clone() {
            request = request.header(AUTHORIZATION, auth);
        }

        let outcome = send_once(request, &mut cancel_rx).await;
        match outcome {
            Ok(mut response) => {
                if response.status().is_success() {
                    if streaming {
                        let (pull_tx, mut pull_rx) = mpsc::unbounded_channel::<ChunkReply>();
                        if ready_tx.send(Ok(ReadyOutcome::Stream(pull_tx))).is_err() {
                            return;
                        }
                        pump_chunks(&mut response, &mut cancel_rx, &mut pull_rx).await;
                        return;
                    }
                    match read_full_body(response, &mut cancel_rx).await {
                        Ok(bytes) => {
                            let _ = ready_tx.send(Ok(ReadyOutcome::FullBody(bytes)));
                            return;
                        }
                        Err(error) => {
                            if error.retryable && attempt < config.max_retries {
                                let wait = config.retry_delay(attempt, None);
                                if !sleep_cancellable(wait, &mut cancel_rx).await {
                                    let _ = ready_tx.send(Err(AppError::cancelled(
                                        "cloud LLM request was cancelled",
                                    )));
                                    return;
                                }
                                attempt += 1;
                                continue;
                            }
                            let _ = ready_tx.send(Err(error));
                            return;
                        }
                    }
                }

                let status = response.status();
                let retry_after = parse_retry_after(response.headers());
                let error_body = match read_full_body(response, &mut cancel_rx).await {
                    Ok(bytes) => bytes,
                    Err(err) if err.is_cancelled() => {
                        let _ = ready_tx.send(Err(err));
                        return;
                    }
                    Err(_) => Vec::new(),
                };
                let error = map_http_error(status, &error_body);
                if error.retryable && attempt < config.max_retries {
                    let wait = config.retry_delay(attempt, retry_after);
                    if !sleep_cancellable(wait, &mut cancel_rx).await {
                        let _ = ready_tx
                            .send(Err(AppError::cancelled("cloud LLM request was cancelled")));
                        return;
                    }
                    attempt += 1;
                    continue;
                }
                let _ = ready_tx.send(Err(error));
                return;
            }
            Err(error) => {
                if error.retryable && attempt < config.max_retries {
                    let wait = config.retry_delay(attempt, None);
                    if !sleep_cancellable(wait, &mut cancel_rx).await {
                        let _ = ready_tx
                            .send(Err(AppError::cancelled("cloud LLM request was cancelled")));
                        return;
                    }
                    attempt += 1;
                    continue;
                }
                let _ = ready_tx.send(Err(error));
                return;
            }
        }
    }
}

async fn send_once(
    request: reqwest::RequestBuilder,
    cancel_rx: &mut watch::Receiver<bool>,
) -> AppResult<Response> {
    tokio::select! {
        biased;
        _ = wait_cancelled(cancel_rx) => Err(AppError::cancelled("cloud LLM request was cancelled")),
        result = request.send() => result.map_err(map_reqwest_error),
    }
}

async fn read_full_body(
    response: Response,
    cancel_rx: &mut watch::Receiver<bool>,
) -> AppResult<Vec<u8>> {
    tokio::select! {
        biased;
        _ = wait_cancelled(cancel_rx) => Err(AppError::cancelled("cloud LLM request was cancelled")),
        result = response.bytes() => result.map(|bytes| bytes.to_vec()).map_err(map_reqwest_error),
    }
}

async fn pump_chunks(
    response: &mut Response,
    cancel_rx: &mut watch::Receiver<bool>,
    pull_rx: &mut mpsc::UnboundedReceiver<ChunkReply>,
) {
    while let Some(reply_tx) = pull_rx.recv().await {
        let next = tokio::select! {
            biased;
            _ = wait_cancelled(cancel_rx) => Err(AppError::cancelled("cloud LLM stream was cancelled")),
            chunk = response.chunk() => chunk
                .map(|opt| opt.map(|bytes| bytes.to_vec()))
                .map_err(map_reqwest_error),
        };
        let done = !matches!(next, Ok(Some(_)));
        if reply_tx.send(next).is_err() || done {
            break;
        }
    }
}

async fn wait_cancelled(cancel_rx: &mut watch::Receiver<bool>) {
    if *cancel_rx.borrow() {
        return;
    }
    while cancel_rx.changed().await.is_ok() {
        if *cancel_rx.borrow() {
            return;
        }
    }
    std::future::pending::<()>().await;
}

async fn sleep_cancellable(delay: Duration, cancel_rx: &mut watch::Receiver<bool>) -> bool {
    if delay.is_zero() {
        return !*cancel_rx.borrow();
    }
    tokio::select! {
        biased;
        _ = wait_cancelled(cancel_rx) => false,
        _ = tokio::time::sleep(delay) => true,
    }
}

fn build_bearer_header(credential: &SecretString) -> AppResult<HeaderValue> {
    let raw = format!("Bearer {}", credential.expose_secret());
    HeaderValue::from_str(&raw).map_err(|_| {
        AppError::validation("API credential contains characters not allowed in an HTTP header")
    })
}

fn parse_retry_after(headers: &HeaderMap) -> Option<Duration> {
    let text = headers.get(RETRY_AFTER)?.to_str().ok()?.trim();
    text.parse::<u64>().ok().map(Duration::from_secs)
}

fn map_reqwest_error(err: reqwest::Error) -> AppError {
    if err.is_timeout() {
        AppError::timeout(format!("cloud LLM request timed out: {err}"))
    } else {
        AppError::network(format!("cloud LLM transport failed: {err}"))
    }
}

fn build_client(
    config: &CloudLlmConfig,
    configure: impl FnOnce(ClientBuilder) -> ClientBuilder,
) -> AppResult<Client> {
    configure(
        Client::builder()
            .connect_timeout(config.connect_timeout())
            .read_timeout(config.read_timeout()),
    )
    .build()
    .map_err(|err| AppError::network(format!("failed to initialize cloud LLM HTTP client: {err}")))
}
