use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use asr_cloud::CloudAsrConfig;
use asr_local::RecognitionTuning;
use audio::AudioConfig;
use dictation_api::{
    AudioSource, HistoryStore, HotkeySource, LearningStore, ModelStore, SecretStore,
    SoundCuePlayer, SystemAudioMuter, TextInjector,
};
use dictation_types::{
    AppError, InputLevel, LlmCapability, Mode, ModeId, ModelDescriptor, ModelId, ProviderId, Term,
    UserSettings,
};
use engine_worker::WorkerCommand;
use llm_cloud::CloudLlmConfig;
use llm_local::{LlmLocalConfig, SubprocessCommand};
use model_store::ModelCatalog;
use pipeline::{FillerLists, PipelineConfig, PipelineEvent};

use crate::{LlmUnavailableKind, RuntimeConfig};

pub struct RuntimeDeps {
    pub audio: Arc<dyn AudioSource>,
    /// System audio source when supported by the host; `None` reports unsupported when selected.
    pub system_audio: Option<Arc<dyn AudioSource>>,
    pub injector: Arc<dyn TextInjector>,
    pub hotkeys: Arc<dyn HotkeySource>,
    pub models: Arc<dyn ModelStore>,
    /// Credential storage for cloud ASR and LLM models; `None` when not available.
    pub secrets: Option<Arc<dyn SecretStore>>,
    pub catalog: ModelCatalog,
    pub workers: BTreeMap<ProviderId, WorkerCommand>,
    pub llm_helpers: BTreeMap<ProviderId, SubprocessCommand>,
    pub llm_config: LlmLocalConfig,
    pub cloud_llm_config: CloudLlmConfig,
    pub cloud_config: CloudAsrConfig,
    pub pipeline_config: PipelineConfig,
    pub audio_config: AudioConfig,
    pub recognition: RecognitionTuning,
    pub config: RuntimeConfig,
    /// Every dictation that ends with text is kept here; `None` when the history could not be
    /// opened, which leaves dictation working.
    pub history: Option<Arc<dyn HistoryStore>>,
    /// Folder where kept recordings are written; `None` skips writing audio files.
    pub recordings_dir: Option<PathBuf>,
    /// Local vocabulary learning observations; `None` when the file could not be opened or
    /// learning storage is not wired.
    pub learning: Option<Arc<dyn LearningStore>>,
    /// Temporarily mutes system audio output while microphone recording runs; `None` when not wired.
    pub audio_muter: Option<Arc<dyn SystemAudioMuter>>,
    /// Plays short start/stop/error sound cues; `None` when not wired.
    pub sound_cues: Option<Arc<dyn SoundCuePlayer>>,
}

/// Why a shortcut-bound mode cannot start recording yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ModeNotReadyReason {
    /// The mode's prompt template needs a target language, and none has been chosen.
    TargetLanguageMissing,
    /// The mode needs a language model, and none has been chosen.
    LlmModelMissing,
    /// The selected language model is not available on this machine right now.
    LlmModelUnavailable,
}

#[derive(Debug, Clone)]
pub enum RuntimeEvent {
    Dictation(PipelineEvent),
    /// Recording has started; how loud the input is can be read from here until it stops.
    Listening(InputLevel),
    /// A dictation was asked for before a speech model was chosen and installed.
    ModelMissing,
    /// A shortcut tried to start dictation, but the selected primary speech model could not be
    /// prepared or its local files are corrupted.
    ModelUnavailable(AppError),
    /// A shortcut tried to run a mode whose required configuration is incomplete or unavailable.
    ModeNotReady {
        mode: ModeId,
        reason: ModeNotReadyReason,
        /// Structured reason why the language model could not be connected, when `reason` is
        /// [`ModeNotReadyReason::LlmModelUnavailable`].
        unavailable: Option<LlmUnavailableKind>,
        /// Diagnostic detail in English for logs only.
        detail: Option<String>,
    },
    ModelLoaded(ModelId),
    /// A dictation or mode shortcut could not start recording (for example unsupported languages,
    /// missing credentials, audio device error, or engine setup failure).
    StartFailed(AppError),
    /// Something went wrong outside a shortcut start attempt: configuring or preloading a model,
    /// watching the keyboard, or running background housekeeping.
    Failed(AppError),
    /// The system stopped watching global shortcuts (for example after permission revocation),
    /// and either an automatic recovery attempt failed or there are no bindings to recover;
    /// recovery keeps retrying on backoff for transient errors, and
    /// [`super::DictationRuntime::configure`] also retries right away.
    ShortcutsStopped,
    /// A floating result overlay should dismiss now (for example because the user pressed global
    /// Escape while the card was open or pressed another dictation/mode shortcut).
    DismissRequested,
}

pub type RuntimeListener = dyn Fn(&RuntimeEvent) + Send + Sync;

/// Mode configuration attached to shortcuts whose `HotkeyBinding::mode_id` names `mode.id`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModeSetup {
    pub mode: Mode,
    /// Optional template (containing `{terms}`) appended to the mode prompt when the prompt has
    /// no `{terms}` placeholder and enabled dictionary terms exist.
    pub dictionary_template: Option<String>,
    /// Language model selected for this mode's language-model step; `None` means not chosen yet.
    pub llm_model_id: Option<ModelId>,
    /// Catalog capability the selected language model must declare; `None` performs no
    /// task-specific capability filter.
    pub required_capability: Option<LlmCapability>,
}

/// What dictations are done with; replaced whole whenever the user changes a setting.
#[derive(Debug, Clone)]
pub struct DictationSetup {
    pub settings: UserSettings,
    /// `None` leaves fillers in.
    pub fillers: Option<FillerLists>,
    /// Personal dictionary terms: manual entries are sent as ASR hotwords when supported, and
    /// all entries (manual and learned) are always applied in cleaning and LLM prompts.
    pub terms: Vec<Term>,
    /// System prompt for post-recognition correction; `None` turns correction off.
    pub correction_prompt: Option<String>,
    /// Optional template (containing `{terms}`) appended to `correction_prompt` when it does not
    /// carry `{terms}` itself and dictionary terms exist.
    pub correction_dictionary_template: Option<String>,
    /// Modes available to shortcuts whose `HotkeyBinding::mode_id` names one of them.
    pub modes: Vec<ModeSetup>,
    /// User-configured cloud speech recognition models (primary and/or fallbacks) built from
    /// catalog cloud providers plus chosen model names and endpoints/regions.
    pub cloud_asrs: Vec<ModelDescriptor>,
    /// User-configured language models (custom cloud endpoints or local model servers) available
    /// alongside the bundled catalog.
    pub custom_llms: Vec<ModelDescriptor>,
    /// Whether local vocabulary learning records observations from completed dictations.
    pub learning_enabled: bool,
}
