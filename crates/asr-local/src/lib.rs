//! On-device speech recognition: shared engine logic plus one small backend per engine.

mod backend;
mod engine;
pub mod error_rate;
mod language_names;
#[cfg(feature = "llama-cpp")]
pub mod llama_cpp;
mod llama_cpp_spec;
pub mod model_facts;
mod session;
#[cfg(feature = "sherpa-onnx")]
pub mod sherpa_onnx;
#[cfg(feature = "sherpa-onnx")]
pub mod sherpa_onnx_diarization;
mod sherpa_onnx_diarization_spec;
mod sherpa_onnx_spec;
mod spoken_text;
mod system_speech_spec;
mod tuning;

use std::sync::Arc;

pub use backend::{BackendSpec, ModelBackend, PartialSpeech, SpeechModel, StreamingSpeechSession};
pub use engine::LocalAsrEngine;
pub use language_names::LanguageNames;
pub use llama_cpp_spec::LlamaCppSpec;
pub use model_facts::capabilities_of;
pub use sherpa_onnx_diarization_spec::SherpaOnnxDiarizationSpec;
pub use sherpa_onnx_spec::SherpaOnnxSpec;
pub use spoken_text::spoken_text;
pub use system_speech_spec::{
    SystemSpeechSpec, check_locale_variants, locale_mappings, resolve_locale_for_language,
};
pub use tuning::{
    BUNDLED_CONFIG, DiarizationTuning, RecognitionTimeoutTuning, RecognitionTuning,
    SystemSpeechAssetTuning,
};

/// Every built-in engine's name and catalog check, available without linking engine libraries.
pub fn built_in_backend_specs() -> Vec<Arc<dyn BackendSpec>> {
    vec![
        Arc::new(SherpaOnnxSpec::new()),
        Arc::new(LlamaCppSpec::new()),
        Arc::new(SystemSpeechSpec::new()),
    ]
}

/// Built-in engines compiled into this program and able to load models in-process.
pub fn built_in_backends() -> Vec<Arc<dyn ModelBackend>> {
    vec![
        #[cfg(feature = "sherpa-onnx")]
        Arc::new(sherpa_onnx::SherpaOnnxBackend::new()),
        #[cfg(feature = "llama-cpp")]
        Arc::new(llama_cpp::LlamaCppBackend::new()),
    ]
}
