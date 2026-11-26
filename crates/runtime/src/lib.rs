//! Puts the dictation together: recording, speech model, shortcuts and insertion, run by the
//! user's settings.

mod asr_fallback;
mod clock;
mod config;
mod learning;
mod llm;
mod presses;
mod runtime;
mod voice_splitter;

pub use asr_fallback::{FallbackAsrEngine, STAGE_ASR, STAGE_ASR_FALLBACK, STAGE_ASR_SKIPPED};
pub use config::{
    AsrFallbackConfig, BUNDLED_CONFIG, CuttingConfig, LearningConfig, RuntimeConfig,
    ShortcutRecoveryConfig,
};
pub use learning::{
    expire_pending, learning_outcome_eligible, observe_correction, observe_history_edit,
};
pub use llm::{
    LlmAvailability, LlmModelAvailability, LlmUnavailableKind, SYSTEM_LLM_ENGINE,
    SYSTEM_TRANSLATE_ENGINE, check_llm_model, check_llm_model_for_macos_version,
    check_system_translation_pairs, check_system_translation_pairs_for_macos_version,
    list_llm_availability, list_llm_availability_for_macos_version,
};
pub use presses::{Press, PressReader};
pub use runtime::{
    DictationRuntime, DictationSetup, ModeNotReadyReason, ModeSetup, RetranscribeResult,
    RuntimeDeps, RuntimeEvent, RuntimeListener, audio_retention_cutoff_ms,
    history_retention_cutoff_ms,
};
