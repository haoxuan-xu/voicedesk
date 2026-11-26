//! One dictation at a time: record, recognise, clean up the text and put it where the user is
//! typing.

mod cancel;
mod clean;
mod config;
mod continuation;
mod correction;
mod dictation;
mod event;
mod filler_languages;
mod incremental_llm;
mod live;
mod llm_call;
mod mode;
mod recognizer;
mod recorder;
mod request;
mod speech_splitter;
mod state;
mod terms;
mod text_chunks;
mod trace;

pub use cancel::CancelHandle;
pub use config::{
    BUNDLED_CONFIG, ContinuationTuning, CorrectionTuning, ModeTuning, PartialTuning, PipelineConfig,
};
pub use dictation::{DictationPipeline, PipelineDeps};
pub use event::{DictationOutcome, PipelineEvent, PipelineListener};
pub use request::{CorrectionRequest, DictationRequest, FillerLists, ModeRequest};
pub use speech_splitter::SpeechSplitter;
pub use state::DictationState;
pub use text_chunks::{RetranscribeOutcome, process_for_retranscribe};
