#![allow(dead_code)]

use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use dictation_api::SecretStore;
use dictation_types::{
    AppError, AppResult, ModelDescriptor, ModelId, ModelKind, PlatformTarget, ProviderId,
    SecretString,
};
use llm_cloud::model_facts;

#[derive(Default)]
pub struct MemorySecretStore {
    values: Mutex<HashMap<String, SecretString>>,
    forced_error: Mutex<Option<AppError>>,
}

impl MemorySecretStore {
    pub fn with_secret(key: &str, value: &str) -> Arc<Self> {
        let store = Self::default();
        store.set(key, value);
        Arc::new(store)
    }

    pub fn set(&self, key: &str, value: &str) {
        self.values
            .lock()
            .unwrap()
            .insert(key.to_owned(), SecretString::new(value));
    }

    pub fn delete(&self, key: &str) {
        self.values.lock().unwrap().remove(key);
    }

    pub fn fail_with(&self, err: Option<AppError>) {
        *self.forced_error.lock().unwrap() = err;
    }

    fn check_error(&self) -> AppResult<()> {
        if let Some(err) = self.forced_error.lock().unwrap().clone() {
            return Err(err);
        }
        Ok(())
    }
}

impl SecretStore for MemorySecretStore {
    fn get_secret(&self, key: &str) -> AppResult<Option<SecretString>> {
        self.check_error()?;
        Ok(self.values.lock().unwrap().get(key).cloned())
    }

    fn set_secret(&self, key: &str, secret: SecretString) -> AppResult<()> {
        self.check_error()?;
        self.values.lock().unwrap().insert(key.to_owned(), secret);
        Ok(())
    }

    fn delete_secret(&self, key: &str) -> AppResult<bool> {
        self.check_error()?;
        Ok(self.values.lock().unwrap().remove(key).is_some())
    }
}

pub fn test_descriptor(endpoint: &str, reasoning_effort: Option<&str>) -> ModelDescriptor {
    let mut engine_settings = vec![
        (
            model_facts::PROTOCOL.to_owned(),
            model_facts::PROTOCOL_CHAT_COMPLETIONS_HTTP.to_owned(),
        ),
        (model_facts::ENDPOINT.to_owned(), endpoint.to_owned()),
        (
            model_facts::SECRET_KEY.to_owned(),
            "test.api_key".to_owned(),
        ),
        (
            model_facts::REMOTE_MODEL.to_owned(),
            "remote-chat-model".to_owned(),
        ),
        (
            model_facts::MAX_CONTEXT_TOKENS.to_owned(),
            "32768".to_owned(),
        ),
    ];
    if let Some(effort) = reasoning_effort {
        engine_settings.push((model_facts::REASONING_EFFORT.to_owned(), effort.to_owned()));
    }
    let descriptor = ModelDescriptor {
        id: ModelId::new("test-cloud-llm"),
        name: "Test Cloud LLM".to_owned(),
        kind: ModelKind::Llm,
        engine: ProviderId::new("test-cloud"),
        group: None,
        license: None,
        capabilities: Vec::new(),
        recommended_for: Vec::new(),
        files: Vec::new(),
        provided_by_system: false,
        runs_in_cloud: true,
        named_paths: Vec::new(),
        engine_settings,
        supported_platforms: PlatformTarget::ALL.to_vec(),
        supported_languages: Vec::new(),
    };
    descriptor.validate().unwrap();
    descriptor
}

#[derive(Debug, Clone)]
pub struct RecordedRequest {
    pub method: String,
    pub path: String,
    pub headers: HashMap<String, String>,
    pub body: Vec<u8>,
}

impl RecordedRequest {
    pub fn json_body(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).expect("recorded request body is valid JSON")
    }
}

pub enum ScriptedReply {
    Json {
        status: u16,
        headers: Vec<(String, String)>,
        body: String,
        delay: Duration,
    },
    Raw {
        status: u16,
        content_type: String,
        body: String,
    },
    Sse {
        chunks: Vec<(Duration, Vec<u8>)>,
    },
    HangHeaders(Duration),
}

impl ScriptedReply {
    pub fn ok_json(body: impl Into<String>) -> Self {
        Self::Json {
            status: 200,
            headers: Vec::new(),
            body: body.into(),
            delay: Duration::ZERO,
        }
    }

    pub fn raw(status: u16, content_type: impl Into<String>, body: impl Into<String>) -> Self {
        Self::Raw {
            status,
            content_type: content_type.into(),
            body: body.into(),
        }
    }

    pub fn error_json(status: u16, body: impl Into<String>) -> Self {
        Self::Json {
            status,
            headers: Vec::new(),
            body: body.into(),
            delay: Duration::ZERO,
        }
    }

    pub fn error_with_header(
        status: u16,
        header_name: &str,
        header_value: &str,
        body: impl Into<String>,
    ) -> Self {
        Self::Json {
            status,
            headers: vec![(header_name.to_owned(), header_value.to_owned())],
            body: body.into(),
            delay: Duration::ZERO,
        }
    }

    pub fn sse_text(events: Vec<&str>) -> Self {
        Self::Sse {
            chunks: events
                .into_iter()
                .map(|event| (Duration::ZERO, event.as_bytes().to_vec()))
                .collect(),
        }
    }
}

pub struct FakeHttpServer {
    addr: SocketAddr,
    requests: Arc<Mutex<Vec<RecordedRequest>>>,
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl FakeHttpServer {
    pub fn start(replies: Vec<ScriptedReply>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback test server");
        listener.set_nonblocking(true).unwrap();
        let addr = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let queue = Arc::new(Mutex::new(VecDeque::from(replies)));
        let stop = Arc::new(AtomicBool::new(false));

        let reqs_ref = Arc::clone(&requests);
        let queue_ref = Arc::clone(&queue);
        let stop_ref = Arc::clone(&stop);

        let join = thread::spawn(move || {
            let mut handlers = Vec::new();
            while !stop_ref.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let reqs = Arc::clone(&reqs_ref);
                        let next_reply = queue_ref.lock().unwrap().pop_front();
                        let stop_conn = Arc::clone(&stop_ref);
                        handlers.push(thread::spawn(move || {
                            handle_connection(stream, reqs, next_reply, stop_conn);
                        }));
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
            for handler in handlers {
                let _ = handler.join();
            }
        });

        Self {
            addr,
            requests,
            stop,
            join: Some(join),
        }
    }

    pub fn endpoint(&self) -> String {
        format!("http://{}/v1/chat/completions", self.addr)
    }

    pub fn base_url(&self) -> String {
        format!("http://{}/v1", self.addr)
    }

    pub fn root_url(&self) -> String {
        format!("http://{}", self.addr)
    }

    pub fn requests(&self) -> Vec<RecordedRequest> {
        self.requests.lock().unwrap().clone()
    }
}

impl Drop for FakeHttpServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = TcpStream::connect(self.addr);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

fn handle_connection(
    mut stream: TcpStream,
    requests: Arc<Mutex<Vec<RecordedRequest>>>,
    reply: Option<ScriptedReply>,
    stop: Arc<AtomicBool>,
) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));

    let Some(recorded) = read_http_request(&stream) else {
        return;
    };
    requests.lock().unwrap().push(recorded);

    let Some(reply) = reply else {
        let _ = write!(
            stream,
            "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        );
        return;
    };

    match reply {
        ScriptedReply::Json {
            status,
            headers,
            body,
            delay,
        } => {
            if !delay.is_zero() && !sleep_until_stopped(delay, &stop) {
                return;
            }
            let reason = status_reason(status);
            let mut head = format!(
                "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n",
                body.len()
            );
            for (name, value) in headers {
                head.push_str(&format!("{name}: {value}\r\n"));
            }
            head.push_str("\r\n");
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(body.as_bytes());
            let _ = stream.flush();
        }
        ScriptedReply::Raw {
            status,
            content_type,
            body,
        } => {
            let reason = status_reason(status);
            let head = format!(
                "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(body.as_bytes());
            let _ = stream.flush();
        }
        ScriptedReply::Sse { chunks } => {
            let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n";
            if stream.write_all(head.as_bytes()).is_err() || stream.flush().is_err() {
                return;
            }
            for (delay, bytes) in chunks {
                if !delay.is_zero() && !sleep_until_stopped(delay, &stop) {
                    return;
                }
                if bytes.is_empty() {
                    continue;
                }
                let frame_head = format!("{:x}\r\n", bytes.len());
                if stream.write_all(frame_head.as_bytes()).is_err()
                    || stream.write_all(&bytes).is_err()
                    || stream.write_all(b"\r\n").is_err()
                    || stream.flush().is_err()
                {
                    return;
                }
            }
            let _ = stream.write_all(b"0\r\n\r\n");
            let _ = stream.flush();
        }
        ScriptedReply::HangHeaders(duration) => {
            let _ = sleep_until_stopped(duration, &stop);
        }
    }
}

fn sleep_until_stopped(duration: Duration, stop: &AtomicBool) -> bool {
    let start = std::time::Instant::now();
    while start.elapsed() < duration {
        if stop.load(Ordering::Relaxed) {
            return false;
        }
        thread::sleep(Duration::from_millis(10));
    }
    !stop.load(Ordering::Relaxed)
}

fn read_http_request(stream: &TcpStream) -> Option<RecordedRequest> {
    let mut reader = BufReader::new(stream);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line).ok()? == 0 {
        return None;
    }
    let mut parts = request_line.split_whitespace();
    let method = parts.next()?.to_owned();
    let path = parts.next()?.to_owned();

    let mut headers = HashMap::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).ok()? == 0 {
            break;
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((name, value)) = trimmed.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_owned());
        }
    }

    let content_length = headers
        .get("content-length")
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = vec![0u8; content_length];
    if content_length > 0 {
        reader.read_exact(&mut body).ok()?;
    }

    Some(RecordedRequest {
        method,
        path,
        headers,
        body,
    })
}

fn status_reason(code: u16) -> &'static str {
    match code {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        422 => "Unprocessable Entity",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "Status",
    }
}
