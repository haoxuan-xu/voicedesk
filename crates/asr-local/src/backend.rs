use std::path::Path;

use dictation_types::{AppError, AppResult, AsrOptions, CancelToken, ModelDescriptor, ProviderId};

use crate::RecognitionTuning;

/// Incremental partial snapshot emitted by a streaming local model session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartialSpeech {
    /// Finalised segments emitted so far in this session, in order.
    pub stable_segments: Vec<String>,
    /// Current tentative text after `stable_segments`; empty when nothing is pending.
    pub pending: String,
}

/// Live streaming session created by [`SpeechModel::start_session`].
pub trait StreamingSpeechSession: Send {
    /// Sends mono PCM samples at the session's sample rate. Returns the latest partial snapshot
    /// when a new update has arrived since the previous call.
    fn push_audio(&mut self, samples: &[f32]) -> AppResult<Option<PartialSpeech>>;

    /// Returns the most recent partial snapshot received so far without ending the session.
    fn partial(&self) -> AppResult<Option<PartialSpeech>> {
        Ok(None)
    }

    /// Ends audio input and returns the finalised segments for this session.
    fn finish(&mut self) -> AppResult<Vec<String>>;

    /// Cancels the session and stops further recognition.
    fn cancel(&mut self) -> AppResult<()> {
        Ok(())
    }
}

/// Dropping it frees its memory.
pub trait SpeechModel: Send + Sync {
    /// `samples` are mono at the rate the catalog entry declares and no longer than it allows.
    /// Cancelling fails at once if the model can stop mid-way, otherwise at its next chance.
    fn recognise(
        &self,
        samples: &[f32],
        sample_rate_hz: u32,
        opts: &AsrOptions,
        cancel: &CancelToken,
    ) -> AppResult<String>;

    /// Recognises complete audio and returns its text segments in order.
    /// Models that only produce one string inherit this wrapper around [`Self::recognise`].
    fn recognise_segments(
        &self,
        samples: &[f32],
        sample_rate_hz: u32,
        opts: &AsrOptions,
        cancel: &CancelToken,
    ) -> AppResult<Vec<String>> {
        let text = self.recognise(samples, sample_rate_hz, opts, cancel)?;
        let trimmed = text.trim();
        if trimmed.is_empty() {
            Ok(Vec::new())
        } else {
            Ok(vec![trimmed.to_owned()])
        }
    }

    /// Starts a streaming session that accepts audio incrementally and emits partial updates.
    /// Models that only recognise complete utterances leave the default unsupported error.
    fn start_session(
        &self,
        _sample_rate_hz: u32,
        _opts: &AsrOptions,
        _partial_min_interval_ms: u64,
        _cancel: &CancelToken,
    ) -> AppResult<Box<dyn StreamingSpeechSession>> {
        Err(AppError::unsupported(
            "this speech model does not support streaming sessions",
        ))
    }

    /// A model that returns false is dropped and reloaded when next needed.
    fn is_usable(&self) -> bool {
        true
    }

    /// Whether this model became unusable because another request cancelled it, rather than
    /// crashing or failing on its own. Callers whose request was never served may reload once.
    fn stopped_by_cancel(&self) -> bool {
        false
    }
}

/// What the rest of the application needs to know about an engine without linking it.
pub trait BackendSpec: Send + Sync {
    /// The engine name catalog entries use to target this engine.
    fn engine_id(&self) -> ProviderId;

    /// Checks the catalog entry without loading the model.
    fn check(&self, model: &ModelDescriptor) -> AppResult<()>;
}

pub trait ModelBackend: BackendSpec {
    /// Cancelling fails at once if the engine can stop mid-load, otherwise at its next chance.
    fn load(
        &self,
        model: &ModelDescriptor,
        dir: &Path,
        tuning: &RecognitionTuning,
        cancel: &CancelToken,
    ) -> AppResult<Box<dyn SpeechModel>>;
}
