use std::sync::Arc;

use dictation_types::{AppError, AudioChunk, InsertOutcome, ModeId, Transcript, TranscriptId};

use crate::DictationState;

pub type PipelineListener = dyn Fn(&PipelineEvent) + Send + Sync;

#[derive(Debug, Clone, PartialEq)]
pub enum PipelineEvent {
    StateChanged {
        id: TranscriptId,
        from: DictationState,
        to: DictationState,
    },
    /// Recognised text while a dictation is under way: `stable` only grows within one dictation
    /// and follows the same cleaning rules as the final text, while `pending` is the tentative
    /// continuation after it that later recognition may rewrite.
    Partial {
        id: TranscriptId,
        stable: String,
        pending: String,
    },
    /// Cleaned spoken input handed to a display-only mode's language-model step.
    ModeInputReady {
        id: TranscriptId,
        mode: ModeId,
        text: String,
    },
    /// Incremental text chunk streamed by a display-only mode's language-model step.
    ModeOutputDelta {
        id: TranscriptId,
        mode: ModeId,
        delta: String,
    },
    /// Language-model post-processing (whole-utterance correction or a non-display mode) has
    /// started for the cleaned transcript.
    LlmProcessing {
        id: TranscriptId,
        /// Mode running the language-model step; `None` for plain dictation correction.
        mode: Option<ModeId>,
    },
    /// The recording stopped by itself, for example when the device went away; what was
    /// recorded is still there to finish with.
    RecordingEnded {
        id: TranscriptId,
        reason: AppError,
    },
    /// Microphone capture has delivered only strict-zero samples past the configured no-signal
    /// timeout while recording continues (`active: true`), or non-zero sound has arrived and the
    /// notice should clear (`active: false`).
    MicrophoneNoSignal {
        id: TranscriptId,
        active: bool,
    },
    Completed {
        outcome: Box<DictationOutcome>,
    },
    Cancelled {
        id: TranscriptId,
    },
    Failed {
        id: TranscriptId,
        error: AppError,
        /// The mode that was running when the failure happened; `None` for plain dictation.
        mode_id: Option<ModeId>,
        /// The text that could not be put anywhere, so it can still be shown to the user.
        text: Option<String>,
        /// Full transcript for `text` or captured audio when available, so history can keep
        /// languages, duration, and timings even when recognition or placement failed.
        transcript: Option<Box<Transcript>>,
        /// Complete audio captured before the failure when keeping recordings, so history can
        /// preserve the recording for manual re-transcription instead of losing speech.
        recorded_audio: Option<Arc<AudioChunk>>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct DictationOutcome {
    /// With `final_text` set to what was inserted or displayed; empty when nothing was said.
    pub transcript: Transcript,
    /// `None` when there was nothing to insert or the mode is display-only.
    pub insert: Option<InsertOutcome>,
    /// Mode that ran for this dictation; `None` for plain dictation.
    pub mode_id: Option<ModeId>,
    /// True when the language model corrected the text and its output was accepted.
    pub corrected: bool,
    /// Cleaned text right before language-model correction ran; `Some` only when `corrected` is
    /// true.
    pub pre_correction_text: Option<String>,
    /// True when a mode's language-model step ran and produced the final text.
    pub mode_applied: bool,
    /// True when a display-only mode's reply hit the language model's output token limit and was
    /// kept for read-only display.
    pub truncated: bool,
    /// Complete captured audio for this dictation when requested; `None` otherwise.
    pub recorded_audio: Option<Arc<AudioChunk>>,
}
