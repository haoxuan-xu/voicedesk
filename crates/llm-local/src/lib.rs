//! Runs a local language model inside a helper subprocess and exposes it as an
//! [`dictation_api::LlmEngine`].

mod config;
mod engine;
pub mod macos_version;
pub mod model_facts;
mod pool;
#[cfg(test)]
mod pool_tests;
mod process;
pub mod template;
pub mod translate_wire;
mod translation;
pub mod wire;

pub use config::{BUNDLED_CONFIG, LlmLocalConfig};
pub use engine::{SubprocessCommand, SubprocessLlmEngine};
pub use macos_version::{
    OsVersion, current_macos_version, macos_version_below_minimum,
    minimum_system_helper_macos_version, parse_minimum_macos_version_json,
};
pub use model_facts::{
    LLAMA_CPP_ENGINE_ID, LlamaCppLlmSpec, format_target_language_for_model, parse_llama_cpp_spec,
};
pub use template::{
    ChatTemplateFamily, RenderOptions, RenderedChatPrompt, render_chat_prompt,
    render_chat_prompt_with_prefix,
};
pub use translate_wire::{
    LanguagePairStatus, LanguagePairStatusItem, TranslatedReply, TranslationAvailability,
    TranslationUnavailableReason,
};
pub use translation::SubprocessTranslationEngine;
pub use wire::{Availability, UnavailableReason};
