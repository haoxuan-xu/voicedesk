use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use dictation_api::{BoxStream, LlmEngine, SecretStore};
use dictation_types::{
    AppError, AppResult, CancelToken, LlmCaps, LlmChunk, LlmRequest, ModelDescriptor, ProviderId,
    SecretString,
};

use crate::config::CloudLlmConfig;
use crate::model_facts::{CloudLlmSpec, parse_model_spec};
use crate::transport::{ByteStream, EstablishedResponse, HttpTransport};
use crate::wire::{SseDecoder, decode_completion_response, encode_request};

struct Inner {
    model: ModelDescriptor,
    spec: CloudLlmSpec,
    secrets: Option<Arc<dyn SecretStore>>,
    transport: HttpTransport,
    running: Mutex<Vec<CancelToken>>,
}

/// Cloud language-model engine configured exclusively from a catalog entry.
#[derive(Clone)]
pub struct CloudLlmEngine {
    inner: Arc<Inner>,
}

impl CloudLlmEngine {
    pub fn new(
        model: ModelDescriptor,
        secrets: Arc<dyn SecretStore>,
        config: CloudLlmConfig,
    ) -> AppResult<Self> {
        Self::build(model, Some(secrets), config)
    }

    /// Builds an engine for a `secretOptional` endpoint that declares no `secretKey`, without
    /// requiring a platform credential store.
    pub fn new_without_secrets(model: ModelDescriptor, config: CloudLlmConfig) -> AppResult<Self> {
        Self::build(model, None, config)
    }

    fn build(
        model: ModelDescriptor,
        secrets: Option<Arc<dyn SecretStore>>,
        config: CloudLlmConfig,
    ) -> AppResult<Self> {
        config.validate()?;
        let spec = parse_model_spec(&model)?;
        if spec.secret_key.is_some() && secrets.is_none() {
            return Err(AppError::validation(format!(
                "model {} declares a secretKey and requires a secret store",
                model.id
            )));
        }
        let transport = HttpTransport::new(config)?;
        Ok(Self {
            inner: Arc::new(Inner {
                model,
                spec,
                secrets,
                transport,
                running: Mutex::new(Vec::new()),
            }),
        })
    }
}

impl Inner {
    fn running(&self) -> MutexGuard<'_, Vec<CancelToken>> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn provider_id(&self) -> ProviderId {
        ProviderId::new(format!("{}/{}", self.model.engine, self.model.id))
    }

    fn load_secret(&self) -> AppResult<Option<SecretString>> {
        let Some(secret_key) = self.spec.secret_key.as_deref() else {
            return if self.spec.secret_optional {
                Ok(None)
            } else {
                Err(AppError::secret_missing(
                    "missing API credential key configuration",
                ))
            };
        };
        let Some(secrets) = self.secrets.as_ref() else {
            return Err(AppError::secret(format!(
                "credential storage is not available for secret key '{secret_key}'"
            )));
        };
        let secret = secrets.get_secret(secret_key)?;
        match secret {
            Some(value) if !value.is_empty() => Ok(Some(value)),
            _ => Err(AppError::secret_missing(format!(
                "missing API credential under secret key '{secret_key}'"
            ))),
        }
    }

    fn register_running(self: &Arc<Self>) -> RunningGuard {
        let token = CancelToken::new();
        self.running().push(token.clone());
        let weak = Arc::downgrade(self);
        RunningGuard {
            token,
            on_drop: Box::new(move |done| {
                if let Some(inner) = weak.upgrade() {
                    inner.running().retain(|other| !other.is_same(done));
                }
            }),
        }
    }
}

struct RunningGuard {
    token: CancelToken,
    on_drop: Box<dyn FnOnce(&CancelToken) + Send>,
}

impl RunningGuard {
    fn token(&self) -> &CancelToken {
        &self.token
    }
}

impl Drop for RunningGuard {
    fn drop(&mut self) {
        self.token.cancel();
        let finish = std::mem::replace(&mut self.on_drop, Box::new(|_| {}));
        finish(&self.token);
    }
}

impl LlmEngine for CloudLlmEngine {
    fn id(&self) -> ProviderId {
        self.inner.provider_id()
    }

    fn capabilities(&self) -> LlmCaps {
        self.inner.spec.caps.clone()
    }

    /// Cancels every in-flight HTTP request and active stream; later requests are unaffected.
    fn interrupt(&self) {
        let running = std::mem::take(&mut *self.inner.running());
        for token in running {
            token.cancel();
        }
    }

    fn complete(&self, req: LlmRequest) -> AppResult<BoxStream<'_, AppResult<LlmChunk>>> {
        let streaming = req.stream.unwrap_or(true);
        let body = encode_request(&self.inner.model.id, &self.inner.spec, &req, streaming)?;
        let secret = self.inner.load_secret()?;
        let guard = self.inner.register_running();

        let response = self.inner.transport.post_json(
            &self.inner.spec.endpoint,
            secret.as_ref(),
            body,
            streaming,
            guard.token(),
        )?;

        match response {
            EstablishedResponse::FullBody(bytes) => {
                let chunk = decode_completion_response(&bytes)?;
                Ok(Box::new(std::iter::once(Ok(chunk))))
            }
            EstablishedResponse::Stream(stream) => Ok(Box::new(CloudCompletionStream {
                stream,
                decoder: SseDecoder::default(),
                _guard: guard,
            })),
        }
    }
}

struct CloudCompletionStream {
    stream: ByteStream,
    decoder: SseDecoder,
    _guard: RunningGuard,
}

impl Iterator for CloudCompletionStream {
    type Item = AppResult<LlmChunk>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some(item) = self.decoder.pop() {
                return Some(item);
            }
            if self.decoder.is_finished() {
                return None;
            }
            match self.stream.next_chunk() {
                Ok(Some(bytes)) => self.decoder.push_bytes(&bytes),
                Ok(None) => self.decoder.finish(),
                Err(error) => {
                    self.decoder.abort();
                    return Some(Err(error));
                }
            }
        }
    }
}
