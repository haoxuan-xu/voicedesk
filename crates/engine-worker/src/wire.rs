//! One JSON line per message; a recognise request is followed by raw sample bytes. Replies
//! carry [`REPLY_MARK`] so engine text on the same stream can be told apart.

use std::collections::BTreeMap;
use std::io::{BufRead, Read, Write};
use std::str::FromStr;

use asr_local::{PartialSpeech, RecognitionTuning};
use dictation_types::{
    AppError, AppResult, ArchiveFormat, AsrOptions, Language, Languages, ModelDescriptor,
    ModelFile, ModelId, ModelKind, PlatformTarget, ProviderId, Term, TermId, TermKind,
};
use serde::{Deserialize, Serialize};

use crate::wire_assets::{
    AssetStatusRequest, InstallAssetRequest, ReleaseAssetRequest, SystemSpeechAssetInstalled,
    SystemSpeechAssetProgress, SystemSpeechAssetReleased, SystemSpeechAssetStatus,
};
pub(crate) use crate::wire_error::WireError;

pub(crate) const REPLY_MARK: &str = "engine-worker-reply ";

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum Request {
    Load(Box<LoadRequest>),
    /// Followed by `samples` samples, each a little-endian `f32`.
    Recognise(RecogniseRequest),
    /// Cancels an in-flight batch `Recognise` without producing a separate reply.
    CancelRecognise,
    StartSession(StartSessionRequest),
    /// Followed by `samples` samples, each a little-endian `f32`.
    PushAudio(PushAudioRequest),
    FinishSession,
    CancelSession,
    AssetStatus(AssetStatusRequest),
    InstallAsset(InstallAssetRequest),
    CancelAssetInstall,
    ReleaseAsset(ReleaseAssetRequest),
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct LoadRequest {
    pub model: WireModel,
    pub dir: String,
    pub thread_share: f32,
    pub execution_provider: String,
    pub load_timeout_ms: u64,
    pub worker_parent_check_ms: u64,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RecogniseRequest {
    pub sample_rate_hz: u32,
    pub samples: usize,
    /// In the format [`Languages`] writes.
    pub languages: String,
    /// Only their spelling crosses to the worker.
    pub hotwords: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct StartSessionRequest {
    pub sample_rate_hz: u32,
    /// In the format [`Languages`] writes.
    pub languages: String,
    /// Only their spelling crosses to the worker.
    pub hotwords: Vec<String>,
    /// Minimum milliseconds between consecutive partial replies; zero disables throttling.
    pub partial_min_interval_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PushAudioRequest {
    pub samples: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PartialReply {
    pub stable_segments: Vec<String>,
    pub pending: String,
}

impl From<PartialSpeech> for PartialReply {
    fn from(partial: PartialSpeech) -> Self {
        Self {
            stable_segments: partial.stable_segments,
            pending: partial.pending,
        }
    }
}

impl From<PartialReply> for PartialSpeech {
    fn from(reply: PartialReply) -> Self {
        Self {
            stable_segments: reply.stable_segments,
            pending: reply.pending,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum Reply {
    Loaded,
    Text(String),
    TextSegments(Vec<String>),
    SessionStarted,
    Partial(PartialReply),
    SessionFinished(Vec<String>),
    SessionCancelled,
    AssetStatus(SystemSpeechAssetStatus),
    AssetProgress(SystemSpeechAssetProgress),
    AssetInstalled(SystemSpeechAssetInstalled),
    AssetInstallCancelled,
    AssetReleased(SystemSpeechAssetReleased),
    Failed(WireError),
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WireModel {
    id: String,
    name: String,
    kind: String,
    engine: String,
    group: Option<String>,
    files: Vec<WireFile>,
    provided_by_system: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    runs_in_cloud: bool,
    named_paths: Vec<(String, String)>,
    engine_settings: Vec<(String, String)>,
    supported_platforms: Vec<String>,
    supported_languages: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct WireFile {
    path: String,
    size_bytes: u64,
    sha256: String,
    download_urls: Vec<String>,
    unpack: Option<String>,
}

const KIND_ASR: &str = "asr";
const KIND_LLM: &str = "llm";
const KIND_VAD: &str = "vad";
const KIND_DIARIZATION: &str = "diarization";

impl From<&ModelDescriptor> for WireModel {
    fn from(model: &ModelDescriptor) -> Self {
        let kind = match model.kind {
            ModelKind::Asr => KIND_ASR,
            ModelKind::Llm => KIND_LLM,
            ModelKind::Vad => KIND_VAD,
            ModelKind::Diarization => KIND_DIARIZATION,
        };
        Self {
            id: model.id.as_str().to_owned(),
            name: model.name.clone(),
            kind: kind.to_owned(),
            engine: model.engine.as_str().to_owned(),
            group: model.group.clone(),
            files: model
                .files
                .iter()
                .map(|file| WireFile {
                    path: file.path.clone(),
                    size_bytes: file.size_bytes,
                    sha256: file.sha256.clone(),
                    download_urls: file.download_urls.clone(),
                    unpack: file.unpack.map(|format| format.as_str().to_owned()),
                })
                .collect(),
            provided_by_system: model.provided_by_system,
            runs_in_cloud: model.runs_in_cloud,
            named_paths: model.named_paths.clone(),
            engine_settings: model.engine_settings.clone(),
            supported_platforms: model
                .supported_platforms
                .iter()
                .map(|platform| platform.as_str().to_owned())
                .collect(),
            supported_languages: model
                .supported_languages
                .iter()
                .map(Language::code)
                .collect(),
        }
    }
}

impl WireModel {
    /// The main program checked the entry before sending it.
    pub(crate) fn into_descriptor(self) -> AppResult<ModelDescriptor> {
        let kind = match self.kind.as_str() {
            KIND_ASR => ModelKind::Asr,
            KIND_LLM => ModelKind::Llm,
            KIND_VAD => ModelKind::Vad,
            KIND_DIARIZATION => ModelKind::Diarization,
            other => {
                return Err(AppError::validation(format!(
                    "unknown kind of model '{other}'"
                )));
            }
        };
        let files = self
            .files
            .into_iter()
            .map(|file| {
                Ok(ModelFile {
                    path: file.path,
                    size_bytes: file.size_bytes,
                    sha256: file.sha256,
                    download_urls: file.download_urls,
                    unpack: file
                        .unpack
                        .as_deref()
                        .map(ArchiveFormat::from_str)
                        .transpose()?,
                })
            })
            .collect::<AppResult<Vec<_>>>()?;
        Ok(ModelDescriptor {
            id: ModelId::new(self.id),
            name: self.name,
            kind,
            engine: ProviderId::new(self.engine),
            group: self.group,
            license: None,
            capabilities: Vec::new(),
            recommended_for: Vec::new(),
            files,
            provided_by_system: self.provided_by_system,
            runs_in_cloud: self.runs_in_cloud,
            named_paths: self.named_paths,
            engine_settings: self.engine_settings,
            supported_platforms: self
                .supported_platforms
                .iter()
                .map(|platform| PlatformTarget::from_str(platform))
                .collect::<AppResult<Vec<_>>>()?,
            supported_languages: self
                .supported_languages
                .iter()
                .map(|language| Language::parse(language))
                .collect::<AppResult<Vec<_>>>()?,
        })
    }
}

impl LoadRequest {
    pub(crate) fn new(
        model: &ModelDescriptor,
        dir: String,
        tuning: &RecognitionTuning,
    ) -> AppResult<Self> {
        let execution_provider = tuning.execution_provider_for(&model.engine)?.to_owned();
        Ok(Self {
            model: WireModel::from(model),
            dir,
            thread_share: tuning.thread_share,
            execution_provider,
            load_timeout_ms: tuning.load_timeout_ms,
            worker_parent_check_ms: tuning.worker_parent_check_ms,
        })
    }

    pub(crate) fn tuning(&self) -> RecognitionTuning {
        let bundled = RecognitionTuning::bundled().expect("bundled recognition configuration");
        let execution_providers =
            BTreeMap::from([(self.model.engine.clone(), self.execution_provider.clone())]);
        RecognitionTuning {
            thread_share: self.thread_share,
            execution_providers,
            load_timeout_ms: self.load_timeout_ms,
            recognition_timeout: bundled.recognition_timeout,
            worker_parent_check_ms: self.worker_parent_check_ms,
            partial_min_interval_ms: bundled.partial_min_interval_ms,
            system_speech_assets: bundled.system_speech_assets,
            diarization: bundled.diarization,
        }
    }
}

fn enabled_hotwords(opts: &AsrOptions) -> Vec<String> {
    opts.hotwords
        .iter()
        .filter(|term| term.enabled)
        .map(|term| term.canonical.clone())
        .collect()
}

fn build_options(languages: &str, hotwords: &[String], streaming: bool) -> AppResult<AsrOptions> {
    let mut opts = AsrOptions::new(Languages::parse(languages)?);
    opts.streaming = streaming;
    let language = opts.languages.primary().clone();
    for (number, word) in hotwords.iter().enumerate() {
        opts.hotwords.push(Term::new(
            TermId::new(number.to_string()),
            word,
            TermKind::default(),
            language.clone(),
        )?);
    }
    Ok(opts)
}

impl RecogniseRequest {
    /// The engine has already checked the rest of `opts`; models only use these parts.
    pub(crate) fn new(samples: usize, sample_rate_hz: u32, opts: &AsrOptions) -> Self {
        Self {
            sample_rate_hz,
            samples,
            languages: opts.languages.code(),
            hotwords: enabled_hotwords(opts),
        }
    }

    pub(crate) fn options(&self) -> AppResult<AsrOptions> {
        build_options(&self.languages, &self.hotwords, false)
    }
}

impl StartSessionRequest {
    pub(crate) fn new(
        sample_rate_hz: u32,
        opts: &AsrOptions,
        partial_min_interval_ms: u64,
    ) -> Self {
        Self {
            sample_rate_hz,
            languages: opts.languages.code(),
            hotwords: enabled_hotwords(opts),
            partial_min_interval_ms,
        }
    }

    pub(crate) fn options(&self) -> AppResult<AsrOptions> {
        build_options(&self.languages, &self.hotwords, true)
    }
}

fn broken(what: &str, err: impl ToString) -> AppError {
    AppError::internal(format!("{what}: {}", err.to_string()))
}

pub(crate) fn write_line<T: Serialize>(
    out: &mut impl Write,
    mark: &str,
    message: &T,
) -> AppResult<()> {
    let text = serde_json::to_string(message).map_err(|err| broken("message not written", err))?;
    out.write_all(mark.as_bytes())
        .and_then(|()| out.write_all(text.as_bytes()))
        .and_then(|()| out.write_all(b"\n"))
        .and_then(|()| out.flush())
        .map_err(|err| broken("message not sent", err))
}

/// `None` when the other side is gone. Engine text on the same stream may be in any encoding
/// (often the system code page), so a line is decoded only once it is known to hold a reply.
pub(crate) fn read_raw_line(input: &mut impl BufRead) -> AppResult<Option<Vec<u8>>> {
    let mut line = Vec::new();
    let read = input
        .read_until(b'\n', &mut line)
        .map_err(|err| broken("message not received", err))?;
    if read == 0 {
        return Ok(None);
    }
    while line
        .last()
        .is_some_and(|byte| matches!(byte, b'\r' | b'\n'))
    {
        line.pop();
    }
    Ok(Some(line))
}

/// Bytes that are not UTF-8 are rejected.
pub(crate) fn parse_bytes<'a, T: Deserialize<'a>>(line: &'a [u8]) -> AppResult<T> {
    serde_json::from_slice(line).map_err(|err| broken("message not understood", err))
}

pub(crate) fn write_samples(out: &mut impl Write, samples: &[f32]) -> AppResult<()> {
    let mut bytes = Vec::with_capacity(samples.len().saturating_mul(size_of::<f32>()));
    for sample in samples {
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    out.write_all(&bytes)
        .and_then(|()| out.flush())
        .map_err(|err| broken("audio not sent", err))
}

/// Memory grows only as samples arrive, so a wrong count fails instead of over-allocating.
pub(crate) fn read_samples(input: &mut impl Read, count: usize) -> AppResult<Vec<f32>> {
    let wanted = count
        .checked_mul(size_of::<f32>())
        .ok_or_else(|| broken("audio not received", "too many samples"))?;
    let mut bytes = Vec::new();
    input
        .take(wanted as u64)
        .read_to_end(&mut bytes)
        .map_err(|err| broken("audio not received", err))?;
    if bytes.len() != wanted {
        return Err(broken("audio not received", "the audio ended early"));
    }
    let (samples, _) = bytes.as_chunks::<{ size_of::<f32>() }>();
    Ok(samples
        .iter()
        .map(|bytes| f32::from_le_bytes(*bytes))
        .collect())
}

#[cfg(test)]
#[path = "wire_tests.rs"]
mod tests;
