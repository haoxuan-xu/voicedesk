use std::borrow::Cow;
use std::sync::Arc;
use std::time::Duration;

use dictation_api::LlmEngine;
use dictation_types::{
    AppError, AppResult, AsrOptions, CancelToken, ErrorKind, Language, Languages, LlmMessage,
    LlmRequest, ModeOutput, OutputTiming, PromptVariable, Term, TokenUsage, TranscriptId,
    TranscriptSegment, TranslationRequest,
};

use crate::ModeRequest;
use crate::llm_call::{
    CallOutcome, DeltaCallback, run as run_llm, run_streaming as run_llm_stream,
};
use crate::terms::{append_dictionary_template, format_terms};

pub(crate) struct ModeResult {
    pub text: String,
    /// True when the mode's language-model step ran and produced the final text.
    pub applied: bool,
    pub token_usage: Option<TokenUsage>,
    /// True when a display-only mode's reply hit the output token limit and was preserved.
    pub truncated: bool,
}

fn skipped(text: &str) -> ModeResult {
    ModeResult {
        text: text.to_owned(),
        applied: false,
        token_usage: None,
        truncated: false,
    }
}

/// Runs a mode's language-model step after text cleaning. Unlike correction, failures and
/// timeouts return an error rather than silently inserting untransformed text, and no
/// change-ratio limit is applied.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run(
    llm: Option<&Arc<dyn LlmEngine>>,
    cleaned: &str,
    segments: &[TranscriptSegment],
    request: &ModeRequest,
    recognition: &AsrOptions,
    terms: &[Term],
    output: OutputTiming,
    cancel: &CancelToken,
    on_start: impl FnOnce(),
    on_delta: Option<DeltaCallback>,
) -> AppResult<ModeResult> {
    let mode = &request.mode;
    if mode.llm.is_none() {
        return Ok(skipped(cleaned));
    }
    if cancel.is_cancelled() {
        return Err(AppError::cancelled("the dictation was cancelled"));
    }
    if cleaned.is_empty() {
        return Ok(skipped(cleaned));
    }
    if output != OutputTiming::AtTheEnd {
        log::warn!(
            target: "pipeline",
            "LLM mode step skipped for mode '{}': output timing '{}' already inserts text before whole-utterance processing",
            mode.id, output
        );
        return Ok(skipped(cleaned));
    }
    if !mode.should_run_llm(cleaned.chars().count()) {
        return Ok(skipped(cleaned));
    }
    let Some(llm) = llm else {
        log::error!(
            target: "pipeline",
            "LLM mode step failed for mode '{}': no language model is available",
            mode.id
        );
        return Err(AppError::llm(format!(
            "mode '{}' requires a language model, but none is available",
            mode.id
        )));
    };

    let mut rendered = mode
        .render_prompt(|variable| match variable {
            PromptVariable::Text => Some(Cow::Borrowed(cleaned)),
            PromptVariable::Languages => Some(Cow::Owned(format_languages(&recognition.languages))),
            PromptVariable::TargetLanguage => request
                .target_language_label
                .as_deref()
                .map(str::trim)
                .filter(|label| !label.is_empty())
                .map(Cow::Borrowed)
                .or_else(|| {
                    mode.target_language
                        .as_ref()
                        .map(|language| Cow::Owned(language.code()))
                }),
            PromptVariable::DictionaryTerms => format_terms(terms).map(Cow::Owned),
            PromptVariable::SelectedText
            | PromptVariable::ClipboardText
            | PromptVariable::AppScene => None,
        })
        .expect("checked mode.llm.is_some() above");

    if rendered.trim().is_empty() {
        log::error!(
            target: "pipeline",
            "LLM mode step failed for mode '{}': rendered prompt is empty",
            mode.id
        );
        return Err(AppError::validation(format!(
            "mode '{}' produced an empty prompt after filling template variables",
            mode.id
        )));
    }

    if !mode.uses(PromptVariable::DictionaryTerms) {
        rendered =
            append_dictionary_template(rendered, request.dictionary_template.as_deref(), terms);
    }

    let messages = if mode.uses(PromptVariable::Text) {
        vec![LlmMessage::user(rendered)]
    } else {
        vec![
            LlmMessage::system(rendered),
            LlmMessage::user(cleaned.to_owned()),
        ]
    };
    let mut llm_request = LlmRequest::new(messages);
    llm_request.model_id = request.model_id.clone();
    llm_request.translation = mode
        .target_language
        .as_ref()
        .map(|target| TranslationRequest {
            text: cleaned.to_owned(),
            source_language: detect_source_language(segments, recognition),
            source_language_candidates: recognition.languages.iter().cloned().collect(),
            target_language: target.clone(),
        });

    let display_only = mode.output == ModeOutput::DisplayOnly;
    let outcome = if display_only {
        llm_request.stream = Some(true);
        let idle = Duration::from_millis(request.tuning.stream_idle_timeout_ms);
        let max_duration = Duration::from_millis(request.tuning.stream_max_duration_ms);
        run_llm_stream(
            Arc::clone(llm),
            llm_request,
            idle,
            max_duration,
            cancel,
            "llm-mode",
            on_delta.unwrap_or_else(|| Box::new(|_| {})),
        )
    } else {
        on_start();
        let timeout = Duration::from_millis(request.tuning.timeout_ms);
        run_llm(Arc::clone(llm), llm_request, timeout, cancel, "llm-mode")
    };
    match outcome {
        CallOutcome::Completed(completion) => {
            if completion.truncated && !display_only {
                log::error!(
                    target: "pipeline",
                    "LLM mode step failed for mode '{}': response was truncated at token limit",
                    mode.id
                );
                return Err(AppError::llm(format!(
                    "mode '{}' language-model step was truncated at the token limit",
                    mode.id
                )));
            }
            let output_text = completion.text.trim();
            if output_text.is_empty() {
                log::error!(
                    target: "pipeline",
                    "LLM mode step failed for mode '{}': empty response",
                    mode.id
                );
                return Err(AppError::llm(format!(
                    "mode '{}' language-model step returned an empty response",
                    mode.id
                )));
            }
            Ok(ModeResult {
                text: output_text.to_owned(),
                applied: true,
                token_usage: completion.usage,
                truncated: completion.truncated,
            })
        }
        CallOutcome::TimedOut => {
            let limit = if display_only {
                request.tuning.stream_idle_timeout_ms
            } else {
                request.tuning.timeout_ms
            };
            log::error!(
                target: "pipeline",
                "LLM mode step timed out for mode '{}' after {} ms",
                mode.id, limit
            );
            Err(AppError::timeout(format!(
                "mode '{}' language-model step timed out after {} ms",
                mode.id, limit
            )))
        }
        CallOutcome::Cancelled => {
            log::info!(target: "pipeline", "LLM mode step cancelled for mode '{}'", mode.id);
            Err(AppError::cancelled("the dictation was cancelled"))
        }
        CallOutcome::Failed(error) => {
            log::error!(
                target: "pipeline",
                "LLM mode step failed for mode '{}' (kind={}): {error}",
                mode.id,
                error.kind.code()
            );
            if !cancel.is_cancelled() && error.kind == ErrorKind::Cancelled {
                Err(AppError::llm(format!(
                    "mode '{}' language-model step was cancelled by the engine: {}",
                    mode.id, error.message
                )))
            } else {
                Err(error)
            }
        }
    }
}

fn format_languages(languages: &Languages) -> String {
    languages
        .iter()
        .map(Language::code)
        .collect::<Vec<_>>()
        .join(", ")
}

fn detect_source_language(
    segments: &[TranscriptSegment],
    recognition: &AsrOptions,
) -> Option<Language> {
    let transcript = text::transcript_from_segments(
        TranscriptId::new("mode-source"),
        segments.to_vec(),
        recognition.languages.clone(),
    );
    if !text::is_code_mixed(&transcript)
        && let Some(dominant) = text::dominant_language(&transcript)
    {
        return Some(dominant);
    }
    if recognition.languages.distinct_languages() == 1 {
        return Some(recognition.languages.primary().clone());
    }
    None
}
