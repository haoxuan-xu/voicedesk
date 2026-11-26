use dictation_types::{
    AppResult, AsrOptions, AudioCaptureConfig, ChineseScript, FillerWord, InsertMethod, Mode,
    ModelId, OutputTiming, Term,
};

use crate::terms::validate_dictionary_template;
use crate::{ContinuationTuning, CorrectionTuning, ModeTuning, PartialTuning};

/// Everything one dictation is to be done with; the caller decides each of it.
#[derive(Debug, Clone)]
pub struct DictationRequest {
    pub capture: AudioCaptureConfig,
    pub recognition: AsrOptions,
    pub insert_method: InsertMethod,
    /// Whether text is updated live at the cursor, inserted as each stretch of speech finishes,
    /// or inserted once recording stops. Speech is recognised while recording goes on either way.
    pub output: OutputTiming,
    /// How much new audio, in milliseconds, is heard before looking for a pause to cut at.
    pub pause_check_ms: u32,
    /// Minimum partial emission interval and streaming poll interval.
    pub partial: PartialTuning,
    /// Cross-utterance leading space window between consecutive dictations.
    pub continuation: ContinuationTuning,
    /// `None` leaves fillers in the text.
    pub fillers: Option<FillerLists>,
    /// `None` leaves Chinese as the model wrote it.
    pub chinese_script: Option<ChineseScript>,
    /// Personal dictionary terms applied during cleaning, correction, and mode prompts regardless
    /// of whether the speech engine accepts hotwords.
    pub terms: Vec<Term>,
    /// `None` skips language-model correction.
    pub correction: Option<CorrectionRequest>,
    /// `None` runs without a mode. When a mode carries a language-model step, it runs in place
    /// of `correction`.
    pub mode: Option<ModeRequest>,
    /// Whether to keep the complete captured audio in [`crate::DictationOutcome::recorded_audio`].
    pub keep_audio: bool,
}

/// Settings for applying a mode during dictation. The caller supplies the mode and any dictionary
/// template; this package holds no built-in modes or prompts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModeRequest {
    pub mode: Mode,
    /// Optional template (containing `{terms}`) appended to the rendered mode prompt when the
    /// mode's prompt template has no `{terms}` placeholder and enabled dictionary terms exist.
    pub dictionary_template: Option<String>,
    /// Optional model-preferred display label for `{target_language}` (for example
    /// `"Japanese (ja)"`) derived from catalog metadata; `None` falls back to the BCP 47 tag.
    pub target_language_label: Option<String>,
    /// `None` leaves the model choice to the engine.
    pub model_id: Option<ModelId>,
    /// Timeout for the mode's language-model step.
    pub tuning: ModeTuning,
}

impl ModeRequest {
    pub fn new(mode: Mode, tuning: ModeTuning) -> Self {
        Self {
            mode,
            dictionary_template: None,
            target_language_label: None,
            model_id: None,
            tuning,
        }
    }

    pub fn with_dictionary_template(mut self, template: impl Into<String>) -> Self {
        self.dictionary_template = Some(template.into());
        self
    }

    pub fn with_target_language_label(mut self, label: impl Into<String>) -> Self {
        self.target_language_label = Some(label.into());
        self
    }

    pub fn validate(&self) -> AppResult<()> {
        self.mode.validate()?;
        self.tuning.validate()?;
        validate_dictionary_template(self.dictionary_template.as_deref(), "mode")
    }
}

/// Settings for correcting recognised text with a language model. The caller supplies the
/// prompt and any dictionary template; this package holds no built-in prompt wording.
#[derive(Debug, Clone, PartialEq)]
pub struct CorrectionRequest {
    /// System prompt guiding the language model; empty or whitespace-only skips correction.
    /// May contain `{terms}` directly.
    pub prompt: String,
    /// Optional template (containing `{terms}`) appended to `prompt` when `prompt` has no
    /// `{terms}` placeholder and enabled dictionary terms exist.
    pub dictionary_template: Option<String>,
    /// `None` leaves the model choice to the engine.
    pub model_id: Option<ModelId>,
    /// Timeout, maximum change ratio, and minimum character length.
    pub tuning: CorrectionTuning,
}

impl CorrectionRequest {
    pub fn new(prompt: impl Into<String>, tuning: CorrectionTuning) -> Self {
        Self {
            prompt: prompt.into(),
            dictionary_template: None,
            model_id: None,
            tuning,
        }
    }

    pub fn with_dictionary_template(mut self, template: impl Into<String>) -> Self {
        self.dictionary_template = Some(template.into());
        self
    }

    pub fn validate(&self) -> AppResult<()> {
        self.tuning.validate()?;
        validate_dictionary_template(self.dictionary_template.as_deref(), "correction")
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FillerLists {
    /// Taken out whatever the language.
    pub universal: Vec<String>,
    /// Taken out from text in their language.
    pub words: Vec<FillerWord>,
}
