use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use dictation_api::{AsrEngine, AsrSession, Clock, SecretStore};
use dictation_types::{
    AppError, AppResult, AsrCaps, AsrOptions, CancelToken, ModelDescriptor, ProviderId,
    SecretString, TranscriptId,
};

use crate::config::CloudAsrConfig;
use crate::model_facts::{CloudModelSpec, parse_model_spec};
use crate::session::{CloudSession, RunningGuard};

struct Inner {
    model: ModelDescriptor,
    spec: CloudModelSpec,
    secrets: Arc<dyn SecretStore>,
    clock: Arc<dyn Clock>,
    config: CloudAsrConfig,
    running: Mutex<Vec<CancelToken>>,
    transcripts: AtomicU64,
}

/// Streaming cloud speech recognition engine configured from a catalog entry.
#[derive(Clone)]
pub struct CloudAsrEngine {
    inner: Arc<Inner>,
}

impl CloudAsrEngine {
    pub fn new(
        model: ModelDescriptor,
        secrets: Arc<dyn SecretStore>,
        clock: Arc<dyn Clock>,
        config: CloudAsrConfig,
    ) -> AppResult<Self> {
        config.validate()?;
        let spec = parse_model_spec(&model)?;
        Ok(Self {
            inner: Arc::new(Inner {
                model,
                spec,
                secrets,
                clock,
                config,
                running: Mutex::new(Vec::new()),
                transcripts: AtomicU64::new(0),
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

    fn next_transcript_id(&self) -> TranscriptId {
        let number = self.transcripts.fetch_add(1, Ordering::Relaxed);
        TranscriptId::new(format!(
            "{}-{}-{number}",
            self.model.id,
            self.clock.now_ms()
        ))
    }

    fn check_options(&self, opts: &AsrOptions) -> AppResult<()> {
        if let Some(wanted) = &opts.model_id
            && wanted != &self.model.id
        {
            return Err(AppError::validation(format!(
                "this engine recognises with model {}, not {wanted}",
                self.model.id
            )));
        }
        let violations = self.spec.caps.check_options(opts, None);
        if violations.is_empty() {
            Ok(())
        } else {
            Err(AppError::unsupported(format!(
                "model {} cannot do what was asked: {violations:?}",
                self.model.id
            )))
        }
    }

    fn load_secret(&self) -> AppResult<SecretString> {
        let secret = self.secrets.get_secret(&self.spec.secret_key)?;
        match secret {
            Some(value) if !value.is_empty() => Ok(value),
            _ => Err(AppError::secret_missing(format!(
                "missing API credential under secret key '{}'",
                self.spec.secret_key
            ))),
        }
    }

    fn register_running(self: &Arc<Self>) -> RunningGuard {
        let token = CancelToken::new();
        self.running().push(token.clone());
        let weak = Arc::downgrade(self);
        RunningGuard::new(token, move |done| {
            if let Some(inner) = weak.upgrade() {
                inner.running().retain(|other| !other.is_same(done));
            }
        })
    }
}

impl AsrEngine for CloudAsrEngine {
    fn id(&self) -> ProviderId {
        self.inner.provider_id()
    }

    fn capabilities(&self) -> AsrCaps {
        self.inner.spec.caps.clone()
    }

    /// Cancels unfinished connections and sessions; work requested afterwards is not affected.
    fn interrupt(&self) {
        let running = std::mem::take(&mut *self.inner.running());
        for token in running {
            token.cancel();
        }
    }

    fn start(&self, opts: AsrOptions) -> AppResult<Box<dyn AsrSession>> {
        self.inner.check_options(&opts)?;
        let secret = self.inner.load_secret()?;
        let running = self.inner.register_running();
        let transcript_id = self.inner.next_transcript_id();

        let session = CloudSession::connect(
            self.inner.model.id.clone(),
            self.inner.provider_id(),
            self.inner.spec.clone(),
            self.inner.config.clone(),
            opts,
            secret,
            Arc::clone(&self.inner.clock),
            transcript_id,
            running,
        )?;
        Ok(Box::new(session))
    }
}
