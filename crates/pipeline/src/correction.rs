use std::sync::Arc;
use std::time::Duration;

use dictation_api::LlmEngine;
use dictation_types::{CancelToken, LlmMessage, LlmRequest, PromptVariable, Term, TokenUsage};

use crate::CorrectionRequest;
use crate::llm_call::{CallOutcome, run as run_llm};
use crate::terms::{append_dictionary_template, format_terms};

pub(crate) struct CorrectionResult {
    pub text: String,
    /// True when the language model produced a reply that passed safety checks.
    pub corrected: bool,
    pub token_usage: Option<TokenUsage>,
}

fn unchanged(text: &str) -> CorrectionResult {
    CorrectionResult {
        text: text.to_owned(),
        corrected: false,
        token_usage: None,
    }
}

/// Runs post-clean correction through `llm`, falling back to `text` without failing the
/// dictation on errors, timeout, cancellation, empty output, or excessive edits.
pub(crate) fn correct(
    llm: &Arc<dyn LlmEngine>,
    text: &str,
    request: &CorrectionRequest,
    terms: &[Term],
    cancel: &CancelToken,
    on_start: impl FnOnce(),
) -> CorrectionResult {
    if cancel.is_cancelled() || text.is_empty() {
        return unchanged(text);
    }
    if request.prompt.trim().is_empty() {
        log::warn!(target: "pipeline", "LLM correction skipped: empty prompt");
        return unchanged(text);
    }
    let system_prompt = build_system_prompt(
        &request.prompt,
        request.dictionary_template.as_deref(),
        terms,
    );
    if system_prompt.trim().is_empty() {
        log::warn!(target: "pipeline", "LLM correction skipped: empty prompt");
        return unchanged(text);
    }
    if text.chars().count() < request.tuning.skip_under_chars {
        return unchanged(text);
    }

    on_start();
    let mut llm_request = LlmRequest::new(vec![
        LlmMessage::system(system_prompt),
        LlmMessage::user(text.to_owned()),
    ]);
    llm_request.model_id = request.model_id.clone();

    let timeout = Duration::from_millis(request.tuning.timeout_ms);
    match run_llm(
        Arc::clone(llm),
        llm_request,
        timeout,
        cancel,
        "llm-correction",
    ) {
        CallOutcome::Completed(completion) => {
            if completion.truncated {
                log::warn!(
                    target: "pipeline",
                    "LLM correction discarded: response was truncated at token limit"
                );
                return unchanged(text);
            }
            let candidate = completion.text.trim();
            if candidate.is_empty() {
                log::warn!(target: "pipeline", "LLM correction discarded: empty response");
                return unchanged(text);
            }
            let ratio = change_ratio(text, candidate);
            if ratio > request.tuning.max_change_ratio {
                log::warn!(
                    target: "pipeline",
                    "LLM correction discarded: change ratio {ratio:.2} exceeded limit {:.2}",
                    request.tuning.max_change_ratio
                );
                return unchanged(text);
            }
            CorrectionResult {
                text: candidate.to_owned(),
                corrected: true,
                token_usage: completion.usage,
            }
        }
        CallOutcome::TimedOut => {
            log::warn!(
                target: "pipeline",
                "LLM correction timed out after {} ms",
                request.tuning.timeout_ms
            );
            unchanged(text)
        }
        CallOutcome::Cancelled => {
            log::info!(target: "pipeline", "LLM correction cancelled");
            unchanged(text)
        }
        CallOutcome::Failed(error) => {
            log::error!(
                target: "pipeline",
                "LLM correction failed (kind={}): {error}",
                error.kind.code()
            );
            unchanged(text)
        }
    }
}

/// Builds the correction system prompt by substituting `{terms}` placeholders only.
///
/// Substitutes `{terms}` directly in `prompt` when present; otherwise, when enabled dictionary
/// terms exist and a non-blank `dictionary_template` is configured, replaces `{terms}` inside the
/// template and appends it to `prompt`. No prompt wording is hard-coded here.
fn build_system_prompt(prompt: &str, dictionary_template: Option<&str>, terms: &[Term]) -> String {
    let placeholder = PromptVariable::DictionaryTerms.placeholder();
    if prompt.contains(&placeholder) {
        let formatted = format_terms(terms);
        return prompt.replace(&placeholder, formatted.as_deref().unwrap_or(""));
    }
    append_dictionary_template(prompt.to_owned(), dictionary_template, terms)
}

/// Ratio of edited Unicode scalar values (`char`s) to the original text's `char` count.
///
/// Measured in `char`s rather than UTF-8 bytes or whitespace-delimited words so multi-byte
/// scripts and unspaced scripts are weighted uniformly. Dividing by the original length catches
/// both heavy rewrites and runaway expansions.
fn change_ratio(original: &str, candidate: &str) -> f64 {
    let original_chars: Vec<char> = original.chars().collect();
    let candidate_chars: Vec<char> = candidate.chars().collect();
    if original_chars.is_empty() {
        return if candidate_chars.is_empty() {
            0.0
        } else {
            f64::INFINITY
        };
    }
    char_edit_distance(&original_chars, &candidate_chars) as f64 / original_chars.len() as f64
}

/// Levenshtein edit distance in Unicode scalar values (`char`s): each insertion, deletion or
/// substitution counts as 1.
fn char_edit_distance(a: &[char], b: &[char]) -> usize {
    let prefix = a.iter().zip(b.iter()).take_while(|(x, y)| x == y).count();
    let a = &a[prefix..];
    let b = &b[prefix..];
    let suffix = a
        .iter()
        .rev()
        .zip(b.iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let a = &a[..a.len() - suffix];
    let b = &b[..b.len() - suffix];

    if a.is_empty() {
        return b.len();
    }
    if b.is_empty() {
        return a.len();
    }

    let (rows, cols) = if a.len() >= b.len() { (a, b) } else { (b, a) };
    let mut prev: Vec<usize> = (0..=cols.len()).collect();
    let mut curr = vec![0; cols.len() + 1];

    for (i, &rc) in rows.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &cc) in cols.iter().enumerate() {
            let cost = usize::from(rc != cc);
            let delete = prev[j + 1] + 1;
            let insert = curr[j] + 1;
            let substitute = prev[j] + cost;
            curr[j + 1] = delete.min(insert).min(substitute);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[cols.len()]
}
