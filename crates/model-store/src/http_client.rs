use std::fmt;
use std::future::Future;
use std::io::{self, Read};
use std::net::{IpAddr, Ipv6Addr};
use std::pin::Pin;
use std::sync::mpsc as std_mpsc;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use dictation_types::{AppError, AppResult};
use reqwest::header::{HeaderMap, HeaderName};
use reqwest::{Client, ClientBuilder, RequestBuilder, StatusCode, Url};
use tokio::sync::mpsc;

use crate::DownloadTuning;

type Task = Pin<Box<dyn Future<Output = ()> + Send + 'static>>;
type Chunk = Box<dyn AsRef<[u8]> + Send>;
type PullReply = std_mpsc::SyncSender<Result<Option<Chunk>, reqwest::Error>>;

struct AsyncRuntime {
    tx: Option<mpsc::UnboundedSender<Task>>,
    thread: Option<thread::JoinHandle<()>>,
}

impl fmt::Debug for AsyncRuntime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AsyncRuntime").finish_non_exhaustive()
    }
}

impl AsyncRuntime {
    fn start() -> AppResult<Self> {
        let (tx, mut rx) = mpsc::unbounded_channel::<Task>();
        let (ready_tx, ready_rx) = std_mpsc::sync_channel::<AppResult<()>>(1);
        let thread = thread::Builder::new()
            .name("model-store-http".to_owned())
            .spawn(move || {
                let runtime = match tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                {
                    Ok(runtime) => runtime,
                    Err(err) => {
                        let _ = ready_tx.send(Err(AppError::network(format!(
                            "failed to set up downloading: {err}"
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
            .map_err(|err| AppError::network(format!("failed to set up downloading: {err}")))?;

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
                    "failed to set up downloading: worker thread stopped",
                ))
            }
        }
    }

    fn spawn(&self, fut: impl Future<Output = ()> + Send + 'static) -> io::Result<()> {
        self.tx
            .as_ref()
            .ok_or_else(|| io::Error::other("download runtime stopped"))?
            .send(Box::pin(fut))
            .map_err(|_| io::Error::other("download runtime stopped"))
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

#[derive(Debug, Clone)]
pub(crate) struct HttpClient {
    client: Client,
    direct_client: Arc<Mutex<Option<Client>>>,
    runtime: Arc<AsyncRuntime>,
    connect_timeout: Duration,
    read_timeout: Duration,
}

impl HttpClient {
    pub(crate) fn new(tuning: &DownloadTuning) -> AppResult<Self> {
        Self::with_options(tuning, |builder| builder)
    }

    fn with_options(
        tuning: &DownloadTuning,
        configure: impl FnOnce(ClientBuilder) -> ClientBuilder,
    ) -> AppResult<Self> {
        let connect_timeout = Duration::from_millis(tuning.connect_timeout_ms);
        let read_timeout = Duration::from_millis(tuning.read_timeout_ms);
        let client = build_client(connect_timeout, read_timeout, configure)?;
        let runtime = Arc::new(AsyncRuntime::start()?);
        Ok(Self {
            client,
            direct_client: Arc::new(Mutex::new(None)),
            runtime,
            connect_timeout,
            read_timeout,
        })
    }

    pub(crate) fn get(&self, url: &str) -> AppResult<HttpRequest> {
        let client = if is_loopback_url(url) {
            self.direct_client()?
        } else {
            self.client.clone()
        };
        Ok(HttpRequest {
            builder: client.get(url),
            runtime: Arc::clone(&self.runtime),
        })
    }

    fn direct_client(&self) -> AppResult<Client> {
        let mut cached = self
            .direct_client
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(client) = cached.as_ref() {
            return Ok(client.clone());
        }
        let client = build_client(
            self.connect_timeout,
            self.read_timeout,
            ClientBuilder::no_proxy,
        )?;
        *cached = Some(client.clone());
        Ok(client)
    }
}

pub(crate) struct HttpRequest {
    builder: RequestBuilder,
    runtime: Arc<AsyncRuntime>,
}

impl HttpRequest {
    pub(crate) fn header(mut self, name: HeaderName, value: &str) -> Self {
        self.builder = self.builder.header(name, value);
        self
    }

    pub(crate) fn send(self) -> io::Result<HttpResponse> {
        let (head_tx, head_rx) = std_mpsc::sync_channel::<Result<ResponseHead, reqwest::Error>>(1);
        let builder = self.builder;
        self.runtime.spawn(drive_request(builder, head_tx))?;
        let head = head_rx
            .recv()
            .map_err(|_| io::Error::other("download runtime stopped before response arrived"))?
            .map_err(map_http_error)?;
        Ok(HttpResponse {
            status: head.status,
            headers: head.headers,
            pull_tx: head.pull_tx,
            pending: None,
            finished: false,
            _runtime: self.runtime,
        })
    }
}

struct ResponseHead {
    status: StatusCode,
    headers: HeaderMap,
    pull_tx: mpsc::UnboundedSender<PullReply>,
}

struct PendingChunk {
    bytes: Chunk,
    offset: usize,
}

pub(crate) struct HttpResponse {
    status: StatusCode,
    headers: HeaderMap,
    pull_tx: mpsc::UnboundedSender<PullReply>,
    pending: Option<PendingChunk>,
    finished: bool,
    _runtime: Arc<AsyncRuntime>,
}

impl HttpResponse {
    pub(crate) fn status(&self) -> StatusCode {
        self.status
    }

    pub(crate) fn headers(&self) -> &HeaderMap {
        &self.headers
    }
}

impl Read for HttpResponse {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        loop {
            if let Some(mut pending) = self.pending.take() {
                let slice = pending.bytes.as_ref().as_ref();
                let take = buf.len().min(slice.len() - pending.offset);
                buf[..take].copy_from_slice(&slice[pending.offset..pending.offset + take]);
                pending.offset += take;
                if pending.offset < slice.len() {
                    self.pending = Some(pending);
                }
                return Ok(take);
            }
            if self.finished {
                return Ok(0);
            }
            let (reply_tx, reply_rx) = std_mpsc::sync_channel(1);
            if self.pull_tx.send(reply_tx).is_err() {
                self.finished = true;
                return Ok(0);
            }
            match reply_rx.recv() {
                Ok(Ok(Some(chunk))) => {
                    if !chunk.as_ref().as_ref().is_empty() {
                        self.pending = Some(PendingChunk {
                            bytes: chunk,
                            offset: 0,
                        });
                    }
                }
                Ok(Ok(None)) => {
                    self.finished = true;
                    return Ok(0);
                }
                Ok(Err(err)) => {
                    self.finished = true;
                    return Err(map_http_error(err));
                }
                Err(_) => {
                    self.finished = true;
                    return Err(io::Error::other(
                        "download runtime stopped while reading response",
                    ));
                }
            }
        }
    }
}

async fn drive_request(
    request: RequestBuilder,
    head_tx: std_mpsc::SyncSender<Result<ResponseHead, reqwest::Error>>,
) {
    let mut response = match request.send().await {
        Ok(response) => response,
        Err(err) => {
            let _ = head_tx.send(Err(err));
            return;
        }
    };
    let (pull_tx, mut pull_rx) = mpsc::unbounded_channel::<PullReply>();
    let head = ResponseHead {
        status: response.status(),
        headers: response.headers().clone(),
        pull_tx,
    };
    if head_tx.send(Ok(head)).is_err() {
        return;
    }
    while let Some(reply_tx) = pull_rx.recv().await {
        let next = response
            .chunk()
            .await
            .map(|opt| opt.map(|bytes| Box::new(bytes) as Chunk));
        let done = !matches!(next, Ok(Some(_)));
        if reply_tx.send(next).is_err() || done {
            break;
        }
    }
}

fn format_error_chain(err: &dyn std::error::Error) -> String {
    let mut message = err.to_string();
    let mut source = err.source();
    while let Some(cause) = source {
        let part = cause.to_string();
        if !part.is_empty() && !message.contains(&part) {
            message.push_str(": ");
            message.push_str(&part);
        }
        source = cause.source();
    }
    message
}

fn map_http_error(err: reqwest::Error) -> io::Error {
    let timed_out = err.is_timeout();
    let sanitized = err.without_url();
    let chain = format_error_chain(&sanitized);
    if timed_out {
        io::Error::new(io::ErrorKind::TimedOut, format!("{chain}: timed out"))
    } else {
        io::Error::other(chain)
    }
}

fn build_client(
    connect_timeout: Duration,
    read_timeout: Duration,
    configure: impl FnOnce(ClientBuilder) -> ClientBuilder,
) -> AppResult<Client> {
    configure(
        Client::builder()
            .connect_timeout(connect_timeout)
            .read_timeout(read_timeout),
    )
    .build()
    .map_err(|err| AppError::network(format!("failed to set up downloading: {err}")))
}

fn is_loopback_host(host: &str) -> bool {
    if let Some(ipv6) = host.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        return ipv6.parse::<Ipv6Addr>().is_ok_and(|ip| {
            ip.is_loopback() || ip.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback())
        });
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        return match ip {
            IpAddr::V4(v4) => v4.is_loopback(),
            IpAddr::V6(v6) => {
                v6.is_loopback() || v6.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback())
            }
        };
    }
    let name = host.strip_suffix('.').unwrap_or(host);
    name.eq_ignore_ascii_case("localhost")
        || name.rsplit_once('.').is_some_and(|(prefix, suffix)| {
            !prefix.is_empty() && suffix.eq_ignore_ascii_case("localhost")
        })
}

fn is_loopback_url(url: &str) -> bool {
    Url::parse(url)
        .ok()
        .and_then(|parsed| parsed.host_str().map(is_loopback_host))
        .unwrap_or(false)
}

#[cfg(test)]
#[path = "http_client_tests.rs"]
mod tests;
