//! WebSocket connection setup, TLS connector construction, and transport error mapping.

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use dictation_types::{AppError, AppResult, SecretString};
use rustls::crypto::CryptoProvider;
use rustls::{ClientConfig, RootCertStore};
use serde::Deserialize;
use tokio::net::TcpStream;
use tokio::sync::oneshot;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::error::Error as WsError;
use tokio_tungstenite::tungstenite::http::header::{AUTHORIZATION, HeaderValue};
use tokio_tungstenite::tungstenite::http::{Response, StatusCode};
use tokio_tungstenite::{
    Connector, MaybeTlsStream, WebSocketStream, connect_async_tls_with_config,
};
use url::Url;

pub(crate) type WsStream = WebSocketStream<MaybeTlsStream<TcpStream>>;

static NATIVE_TLS_CONFIG: OnceLock<Result<Arc<ClientConfig>, String>> = OnceLock::new();

/// Scheme prefix used in the HTTP `Authorization` header during the WebSocket upgrade.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AuthScheme {
    Bearer,
    Token,
}

impl AuthScheme {
    fn prefix(self) -> &'static str {
        match self {
            Self::Bearer => "Bearer",
            Self::Token => "Token",
        }
    }
}

/// Returns the process default crypto provider or a fallback provider so TLS and random
/// generation never panic when multiple providers are linked without installing a default.
pub(crate) fn crypto_provider() -> Arc<CryptoProvider> {
    CryptoProvider::get_default()
        .cloned()
        .unwrap_or_else(|| Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
}

pub(crate) fn build_tls_connector(endpoint: &str) -> AppResult<Connector> {
    let parsed = Url::parse(endpoint)
        .map_err(|err| AppError::validation(format!("invalid WebSocket endpoint: {err}")))?;
    if parsed.scheme() == "ws" {
        return Ok(Connector::Plain);
    }
    let config = native_tls_config().map_err(AppError::network)?;
    Ok(Connector::Rustls(config))
}

fn native_tls_config() -> Result<Arc<ClientConfig>, String> {
    NATIVE_TLS_CONFIG
        .get_or_init(|| {
            let mut roots = RootCertStore::empty();
            let loaded = rustls_native_certs::load_native_certs();
            let (added, _) = roots.add_parsable_certificates(loaded.certs);
            if added == 0 {
                return Err(format!(
                    "could not load system root certificates for TLS ({:?})",
                    loaded.errors
                ));
            }
            let config = ClientConfig::builder_with_provider(crypto_provider())
                .with_safe_default_protocol_versions()
                .map_err(|err| format!("could not initialize TLS configuration: {err}"))?
                .with_root_certificates(roots)
                .with_no_client_auth();
            Ok(Arc::new(config))
        })
        .clone()
}

fn redact_endpoint(raw: &str) -> String {
    if let Ok(mut parsed) = Url::parse(raw) {
        let _ = parsed.set_username("");
        let _ = parsed.set_password(None);
        parsed.set_query(None);
        parsed.set_fragment(None);
        return parsed.to_string();
    }
    raw.split(['?', '#']).next().unwrap_or(raw).to_owned()
}

pub(crate) async fn connect_websocket(
    endpoint: &str,
    credential: &SecretString,
    auth_scheme: AuthScheme,
    timeout: Duration,
    cancel_rx: &mut oneshot::Receiver<()>,
) -> AppResult<WsStream> {
    let safe_endpoint = redact_endpoint(endpoint);
    let mut request = endpoint.into_client_request().map_err(|err| {
        log::error!(
            target: "asr_cloud",
            "Invalid WebSocket endpoint '{safe_endpoint}': {err}"
        );
        AppError::validation(format!(
            "invalid WebSocket endpoint '{safe_endpoint}': {err}"
        ))
    })?;
    let header_value = format!("{} {}", auth_scheme.prefix(), credential.expose_secret());
    let auth = HeaderValue::from_str(&header_value).map_err(|_| {
        AppError::validation("API credential contains characters not allowed in an HTTP header")
    })?;
    request.headers_mut().insert(AUTHORIZATION, auth);

    let connector = build_tls_connector(endpoint)?;
    let connect_fut = connect_async_tls_with_config(request, None, true, Some(connector));
    let timed = tokio::time::timeout(timeout, connect_fut);
    tokio::pin!(timed);

    let result = tokio::select! {
        biased;
        _ = &mut *cancel_rx => {
            return Err(AppError::cancelled("cloud recognition connection was stopped"));
        }
        outcome = &mut timed => outcome,
    };

    match result {
        Ok(Ok((stream, _response))) => Ok(stream),
        Ok(Err(err)) => {
            let mapped = map_ws_error(err);
            log::error!(
                target: "asr_cloud",
                "Cloud ASR connection to '{safe_endpoint}' failed (kind={}): {mapped}",
                mapped.kind.code()
            );
            Err(mapped)
        }
        Err(_) => {
            log::error!(
                target: "asr_cloud",
                "Cloud ASR connection to '{safe_endpoint}' timed out"
            );
            Err(AppError::timeout(
                "timed out connecting to remote recognition service",
            ))
        }
    }
}

pub(crate) fn map_ws_error(err: WsError) -> AppError {
    match err {
        WsError::Http(response) => map_handshake_response(&response),
        WsError::Url(url_err) => {
            AppError::validation(format!("invalid WebSocket endpoint: {url_err}"))
        }
        WsError::ConnectionClosed
        | WsError::AlreadyClosed
        | WsError::Io(_)
        | WsError::Tls(_)
        | WsError::Protocol(_)
        | WsError::Utf8(_)
        | WsError::Capacity(_)
        | WsError::AttackAttempt
        | WsError::WriteBufferFull(_)
        | WsError::HttpFormat(_) => AppError::network(format!("WebSocket transport failed: {err}")),
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ErrorCodeValue {
    Text(String),
    Number(u64),
}

impl ErrorCodeValue {
    fn into_text(self) -> String {
        match self {
            Self::Text(text) => text,
            Self::Number(num) => num.to_string(),
        }
    }
}

#[derive(Deserialize)]
struct HandshakeErrorBody {
    #[serde(default)]
    err_code: Option<ErrorCodeValue>,
    #[serde(default)]
    error_type: Option<String>,
    #[serde(default)]
    error_code: Option<ErrorCodeValue>,
    #[serde(default)]
    code: Option<ErrorCodeValue>,
    #[serde(default)]
    err_msg: Option<String>,
    #[serde(default)]
    error_message: Option<String>,
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    request_id: Option<String>,
}

fn map_handshake_response(response: &Response<Option<Vec<u8>>>) -> AppError {
    let status = response.status();
    let mut message = format!("remote recognition handshake failed with HTTP {status}");
    if let Some(body) = response.body().as_deref()
        && let Ok(parsed) = serde_json::from_slice::<HandshakeErrorBody>(body)
    {
        let code = parsed
            .err_code
            .map(ErrorCodeValue::into_text)
            .or(parsed.error_type)
            .or_else(|| parsed.error_code.map(ErrorCodeValue::into_text))
            .or_else(|| parsed.code.map(ErrorCodeValue::into_text))
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        let detail = parsed
            .err_msg
            .or(parsed.error_message)
            .or(parsed.message)
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        let request_id = parsed
            .request_id
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        if let Some(code) = code {
            message.push_str(&format!(" ({code})"));
        }
        if let Some(detail) = detail {
            message.push_str(&format!(": {detail}"));
        }
        if let Some(id) = request_id {
            message.push_str(&format!(" [request_id={id}]"));
        }
    }
    match status {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
            AppError::authentication_failed(message)
        }
        StatusCode::TOO_MANY_REQUESTS => AppError::rate_limited(message),
        StatusCode::REQUEST_TIMEOUT | StatusCode::GATEWAY_TIMEOUT => AppError::timeout(message),
        s if s.is_client_error() => AppError::asr(message).with_retryable(false),
        s if s.is_server_error() => AppError::asr(message).with_retryable(true),
        _ => AppError::network(message),
    }
}
