use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use asr_local::{BackendSpec, ModelBackend, RecognitionTuning, SpeechModel};
use dictation_api::{AsrEngine, AsrSession, SecretStore};
use dictation_types::{
    AppError, AppResult, AsrCaps, AsrOptions, CancelToken, ModelDescriptor, ProviderId,
    RequestRoute, SecretString, Transcript, TranscriptId, TranscriptSegment,
};

use crate::STAGE_ASR;

#[derive(Clone)]
pub(super) enum LocalReply {
    Text(String),
    Fail(AppError),
}

pub(super) struct ScriptedLocalBackend {
    pub(super) engine_id: String,
    pub(super) replies: Arc<Mutex<HashMap<String, LocalReply>>>,
    pub(super) calls: Arc<Mutex<Vec<String>>>,
}

struct ScriptedLocalModel {
    model_id: String,
    replies: Arc<Mutex<HashMap<String, LocalReply>>>,
    calls: Arc<Mutex<Vec<String>>>,
}

impl SpeechModel for ScriptedLocalModel {
    fn recognise(
        &self,
        _samples: &[f32],
        _sample_rate_hz: u32,
        _opts: &AsrOptions,
        _cancel: &CancelToken,
    ) -> AppResult<String> {
        self.calls.lock().unwrap().push(self.model_id.clone());
        match self.replies.lock().unwrap().get(&self.model_id).cloned() {
            Some(LocalReply::Text(text)) => Ok(text),
            Some(LocalReply::Fail(err)) => Err(err),
            None => Ok(format!("from {}", self.model_id)),
        }
    }
}

impl BackendSpec for ScriptedLocalBackend {
    fn engine_id(&self) -> ProviderId {
        ProviderId::new(&self.engine_id)
    }

    fn check(&self, _model: &ModelDescriptor) -> AppResult<()> {
        Ok(())
    }
}

impl ModelBackend for ScriptedLocalBackend {
    fn load(
        &self,
        model: &ModelDescriptor,
        _dir: &Path,
        _tuning: &RecognitionTuning,
        _cancel: &CancelToken,
    ) -> AppResult<Box<dyn SpeechModel>> {
        Ok(Box::new(ScriptedLocalModel {
            model_id: model.id.as_str().to_owned(),
            replies: Arc::clone(&self.replies),
            calls: Arc::clone(&self.calls),
        }))
    }
}

#[derive(Default)]
pub(super) struct FakeSecretStore {
    values: Mutex<HashMap<String, SecretString>>,
    forced_error: Mutex<Option<AppError>>,
}

impl FakeSecretStore {
    pub(super) fn set(&self, key: &str, value: &str) {
        self.values
            .lock()
            .unwrap()
            .insert(key.to_owned(), SecretString::new(value));
    }

    pub(super) fn delete(&self, key: &str) {
        self.values.lock().unwrap().remove(key);
    }

    pub(super) fn fail_with(&self, err: AppError) {
        *self.forced_error.lock().unwrap() = Some(err);
    }

    fn check_error(&self) -> AppResult<()> {
        match self.forced_error.lock().unwrap().clone() {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }
}

impl SecretStore for FakeSecretStore {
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

pub(super) enum CloudReply {
    Text(String),
    Fail(AppError),
}

#[derive(Clone)]
pub(super) struct FakeCloudEngine {
    pub(super) model: ModelDescriptor,
    pub(super) caps: AsrCaps,
    pub(super) secret_key: String,
    pub(super) secrets: Arc<dyn SecretStore>,
    pub(super) replies: Arc<Mutex<HashMap<String, CloudReply>>>,
    pub(super) calls: Arc<Mutex<Vec<String>>>,
}

struct FakeCloudSession {
    engine: FakeCloudEngine,
    opts: AsrOptions,
    samples: Vec<f32>,
}

impl AsrSession for FakeCloudSession {
    fn push_audio(&mut self, samples: &[f32]) -> AppResult<Option<Transcript>> {
        self.samples.extend_from_slice(samples);
        Ok(None)
    }

    fn finish(&mut self) -> AppResult<Transcript> {
        self.engine.transcribe(&self.samples, self.opts.clone())
    }
}

impl AsrEngine for FakeCloudEngine {
    fn id(&self) -> ProviderId {
        ProviderId::new(format!("{}/{}", self.model.engine, self.model.id))
    }

    fn capabilities(&self) -> AsrCaps {
        self.caps.clone()
    }

    fn interrupt(&self) {}

    fn start(&self, opts: AsrOptions) -> AppResult<Box<dyn AsrSession>> {
        Ok(Box::new(FakeCloudSession {
            engine: self.clone(),
            opts,
            samples: Vec::new(),
        }))
    }

    fn transcribe(&self, _samples: &[f32], opts: AsrOptions) -> AppResult<Transcript> {
        self.calls
            .lock()
            .unwrap()
            .push(self.model.id.as_str().to_owned());
        if let Some(wanted) = &opts.model_id
            && wanted != &self.model.id
        {
            return Err(AppError::validation(format!(
                "wrong model {wanted}, expected {}",
                self.model.id
            )));
        }
        let secret = self.secrets.get_secret(&self.secret_key)?;
        if secret.is_none_or(|s| s.is_empty()) {
            return Err(AppError::secret_missing("missing cloud credential"));
        }
        let text = match self.replies.lock().unwrap().get(self.model.id.as_str()) {
            Some(CloudReply::Text(text)) => text.clone(),
            Some(CloudReply::Fail(err)) => return Err(err.clone()),
            None => format!("from {}", self.model.id),
        };
        let mut transcript = Transcript::new(
            TranscriptId::new(format!("t-{}", self.model.id)),
            text.clone(),
            opts.languages,
        );
        transcript.segments = vec![TranscriptSegment::new(text, 0, 1)?];
        transcript.add_route(RequestRoute::remote(
            STAGE_ASR,
            self.id(),
            Some(self.model.id.clone()),
            "wss://example.invalid/ws",
        ));
        Ok(transcript)
    }
}
