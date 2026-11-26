use crate::{AppError, AppResult, Language, ModelId, TokenUsage};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LlmCaps {
    pub supports_streaming: bool,
    pub max_context_tokens: Option<u32>,
    pub operates_locally: bool,
}

impl LlmCaps {
    /// An engine with no declared context limit.
    pub fn new(operates_locally: bool, supports_streaming: bool) -> Self {
        Self {
            supports_streaming,
            max_context_tokens: None,
            operates_locally,
        }
    }

    pub fn validate(&self) -> AppResult<()> {
        if self.max_context_tokens == Some(0) {
            return Err(AppError::validation(
                "LLM max_context_tokens must be greater than 0 when specified",
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LlmRole {
    System,
    User,
    Assistant,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LlmMessage {
    pub role: LlmRole,
    pub content: String,
}

impl LlmMessage {
    pub fn system(content: impl Into<String>) -> Self {
        Self {
            role: LlmRole::System,
            content: content.into(),
        }
    }

    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: LlmRole::User,
            content: content.into(),
        }
    }

    pub fn assistant(content: impl Into<String>) -> Self {
        Self {
            role: LlmRole::Assistant,
            content: content.into(),
        }
    }
}

/// Structured translation input for translation-only engines that do not consume chat prompts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranslationRequest {
    pub text: String,
    /// Detected source language when ASR reported a single language or only one dictation
    /// language was configured.
    pub source_language: Option<Language>,
    /// Ordered dictation languages configured by the user, used as candidates when
    /// `source_language` is unset.
    pub source_language_candidates: Vec<Language>,
    pub target_language: Language,
}

/// Settings left `None` are up to the engine.
#[derive(Debug, Clone, PartialEq)]
pub struct LlmRequest {
    pub model_id: Option<ModelId>,
    pub messages: Vec<LlmMessage>,
    pub temperature: Option<f32>,
    pub max_tokens: Option<u32>,
    pub stream: Option<bool>,
    pub translation: Option<TranslationRequest>,
}

impl LlmRequest {
    pub fn new(messages: Vec<LlmMessage>) -> Self {
        Self {
            model_id: None,
            messages,
            temperature: None,
            max_tokens: None,
            stream: None,
            translation: None,
        }
    }

    pub fn with_model(mut self, model_id: ModelId) -> Self {
        self.model_id = Some(model_id);
        self
    }

    pub fn with_translation(mut self, translation: TranslationRequest) -> Self {
        self.translation = Some(translation);
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LlmChunk {
    pub delta: String,
    pub is_final: bool,
    /// Usually only on the last chunk.
    pub usage: Option<TokenUsage>,
    /// True when generation stopped at the output token limit rather than a natural end token.
    pub truncated: bool,
}

impl LlmChunk {
    pub fn text(delta: impl Into<String>) -> Self {
        Self {
            delta: delta.into(),
            is_final: false,
            usage: None,
            truncated: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LlmCompletion {
    pub text: String,
    pub usage: Option<TokenUsage>,
    /// True when generation stopped at the output token limit rather than a natural end token.
    pub truncated: bool,
}
