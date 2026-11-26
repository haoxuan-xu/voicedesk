//! Sentence-aware text chunking and reusable chunked LLM processing helpers shared by live
//! dictation finalization, incremental per-segment processing, and offline re-transcription.

use std::sync::Arc;
use std::time::Instant;

use dictation_api::LlmEngine;
use dictation_types::{
    AppResult, AsrOptions, CancelToken, ChineseScript, ModeOutput, OutputTiming, Term, TokenUsage,
    TranscriptSegment,
};

use crate::clean::clean;
use crate::correction;
use crate::mode;
use crate::trace::elapsed_ms;
use crate::{CorrectionRequest, FillerLists, ModeRequest};

/// Whether a mode's language-model pass operates locally per segment/sentence (non-display
/// translation modes) rather than requiring the entire utterance at once.
pub(crate) fn is_chunkable_mode(mode_request: &ModeRequest) -> bool {
    mode_request.mode.llm.is_some()
        && mode_request.mode.output != ModeOutput::DisplayOnly
        && mode_request.mode.target_language.is_some()
}

/// Splits `text` into chunks of at most `max_chars` Unicode scalar values, preferring sentence
/// boundaries (keeping trailing closing quotes/brackets attached and ignoring decimal points),
/// then clause punctuation or whitespace, and hard-splitting only as a last resort.
pub(crate) fn split_for_llm(text: &str, max_chars: usize) -> Vec<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if max_chars == 0 || trimmed.chars().count() <= max_chars {
        return vec![trimmed.to_owned()];
    }

    let mut chunks = Vec::new();
    let mut rest = trimmed;
    while !rest.is_empty() {
        let chars: Vec<(usize, char)> = rest.char_indices().collect();
        if chars.len() <= max_chars {
            chunks.push(rest.to_owned());
            break;
        }
        let mut last_sentence_end = None;
        let mut last_clause_end = None;
        let mut last_space = None;
        let hard_byte = chars[max_chars - 1].0 + chars[max_chars - 1].1.len_utf8();

        for idx in 0..max_chars {
            let (byte_idx, ch) = chars[idx];
            let after_byte = byte_idx + ch.len_utf8();
            if is_sentence_break(&chars, idx) {
                let end = include_closing_trailers(&chars, idx + 1, max_chars);
                last_sentence_end = Some(end);
            } else if is_clause_break(ch) {
                let end = include_closing_trailers(&chars, idx + 1, max_chars);
                last_clause_end = Some(end);
            } else if ch.is_whitespace() {
                last_space = Some(after_byte);
            }
        }

        let split_at = last_sentence_end
            .or(last_clause_end)
            .or(last_space)
            .unwrap_or(hard_byte);
        let piece = rest[..split_at].trim();
        if !piece.is_empty() {
            chunks.push(piece.to_owned());
        }
        rest = rest[split_at..].trim_start();
    }
    chunks
}

fn is_sentence_break(chars: &[(usize, char)], idx: usize) -> bool {
    let ch = chars[idx].1;
    if ch == '.' {
        let prev_digit = idx > 0 && chars[idx - 1].1.is_ascii_digit();
        let next_digit = chars.get(idx + 1).is_some_and(|(_, c)| c.is_ascii_digit());
        return !(prev_digit && next_digit);
    }
    matches!(ch, '。' | '！' | '？' | '!' | '?' | '\n' | '\r' | '؟' | '।')
}

fn is_clause_break(ch: char) -> bool {
    matches!(ch, '，' | '；' | '、' | ',' | ';' | ':' | '：')
}

fn is_closing_trailer(ch: char) -> bool {
    matches!(
        ch,
        '"' | '\'' | ')' | ']' | '”' | '’' | '」' | '』' | '）' | '】' | '》'
    )
}

fn include_closing_trailers(chars: &[(usize, char)], mut next: usize, limit: usize) -> usize {
    while next < limit && is_closing_trailer(chars[next].1) {
        next += 1;
    }
    if next < chars.len() {
        chars[next].0
    } else {
        let last = chars[chars.len() - 1];
        last.0 + last.1.len_utf8()
    }
}

pub(crate) fn join_text_pieces(pieces: &[String]) -> String {
    let segments: Vec<TranscriptSegment> = pieces
        .iter()
        .map(|text| text.trim())
        .filter(|text| !text.is_empty())
        .map(|text| TranscriptSegment {
            text: text.to_owned(),
            start_ms: 0,
            end_ms: 0,
            language: None,
            confidence: None,
            is_final: true,
        })
        .collect();
    text::join_segment_texts(&segments).trim().to_owned()
}

pub(crate) fn accumulate_usage(acc: &mut Option<TokenUsage>, next: Option<TokenUsage>) {
    let Some(next) = next else {
        return;
    };
    match acc {
        Some(existing) => {
            existing.prompt_tokens = existing.prompt_tokens.saturating_add(next.prompt_tokens);
            existing.completion_tokens = existing
                .completion_tokens
                .saturating_add(next.completion_tokens);
            existing.total_tokens = existing.total_tokens.saturating_add(next.total_tokens);
        }
        None => *acc = Some(next),
    }
}

pub(crate) fn correction_with_min_chars(
    request: &CorrectionRequest,
    skip_under_chars: usize,
) -> CorrectionRequest {
    let mut next = request.clone();
    next.tuning.skip_under_chars = skip_under_chars;
    next
}

pub(crate) fn mode_without_min_chars(request: &ModeRequest) -> ModeRequest {
    let mut next = request.clone();
    if let Some(step) = &mut next.mode.llm {
        step.skip_under_chars = None;
    }
    next
}

pub(crate) struct ChunkedCorrectionOutcome {
    pub text: String,
    pub corrected: bool,
    pub token_usage: Option<TokenUsage>,
    pub llm_ms: Option<u64>,
}

/// Runs post-clean correction across sentence-aware chunks of `cleaned`. Checks `skip_under_chars`
/// once on the full utterance so short trailing chunks after a split are never skipped.
pub(crate) fn run_chunked_correction(
    llm: &Arc<dyn LlmEngine>,
    cleaned: &str,
    request: &CorrectionRequest,
    terms: &[Term],
    cancel: &CancelToken,
    mut on_start: impl FnMut(),
) -> ChunkedCorrectionOutcome {
    if cleaned.chars().count() < request.tuning.skip_under_chars {
        return ChunkedCorrectionOutcome {
            text: cleaned.to_owned(),
            corrected: false,
            token_usage: None,
            llm_ms: None,
        };
    }
    let chunk_req = correction_with_min_chars(request, 0);
    let mut outputs = Vec::new();
    let mut usage = None;
    let mut llm_ms = 0u64;
    let mut ran = false;
    let mut any_corrected = false;
    let mut notified = false;
    for chunk in split_for_llm(cleaned, request.tuning.max_chunk_chars) {
        if cancel.is_cancelled() {
            break;
        }
        let started = Instant::now();
        let mut called = false;
        let result = correction::correct(llm, &chunk, &chunk_req, terms, cancel, || {
            called = true;
            if !notified {
                notified = true;
                on_start();
            }
        });
        if called {
            ran = true;
            llm_ms = llm_ms.saturating_add(elapsed_ms(started));
        }
        accumulate_usage(&mut usage, result.token_usage);
        let piece = if result.corrected {
            any_corrected = true;
            text::restore_terms(&result.text, terms)
        } else {
            result.text
        };
        outputs.push(piece);
    }
    ChunkedCorrectionOutcome {
        text: join_text_pieces(&outputs),
        corrected: any_corrected,
        token_usage: usage,
        llm_ms: ran.then_some(llm_ms),
    }
}

pub(crate) struct ChunkedModeOutcome {
    pub text: String,
    pub applied: bool,
    pub token_usage: Option<TokenUsage>,
    pub llm_ms: Option<u64>,
}

/// Runs a chunkable non-display mode (such as translation) across sentence-aware chunks of
/// `cleaned`. Checks `mode.should_run_llm` once on the full utterance so short trailing chunks are
/// never left untranslated.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_chunked_mode(
    llm: Option<&Arc<dyn LlmEngine>>,
    cleaned: &str,
    segments: &[TranscriptSegment],
    request: &ModeRequest,
    recognition: &AsrOptions,
    terms: &[Term],
    cancel: &CancelToken,
    mut on_start: impl FnMut(),
) -> AppResult<ChunkedModeOutcome> {
    if cleaned.is_empty() || !request.mode.should_run_llm(cleaned.chars().count()) {
        return Ok(ChunkedModeOutcome {
            text: cleaned.to_owned(),
            applied: false,
            token_usage: None,
            llm_ms: None,
        });
    }
    let chunk_req = mode_without_min_chars(request);
    let mut outputs = Vec::new();
    let mut usage = None;
    let mut llm_ms = 0u64;
    let mut applied = false;
    let mut notified = false;
    for chunk in split_for_llm(cleaned, request.tuning.max_chunk_chars) {
        let started = Instant::now();
        let result = mode::run(
            llm,
            &chunk,
            segments,
            &chunk_req,
            recognition,
            terms,
            OutputTiming::AtTheEnd,
            cancel,
            || {
                if !notified {
                    notified = true;
                    on_start();
                }
            },
            None,
        )?;
        if result.applied {
            applied = true;
            llm_ms = llm_ms.saturating_add(elapsed_ms(started));
        }
        accumulate_usage(&mut usage, result.token_usage);
        outputs.push(result.text);
    }
    Ok(ChunkedModeOutcome {
        text: join_text_pieces(&outputs),
        applied,
        token_usage: usage,
        llm_ms: applied.then_some(llm_ms),
    })
}

/// Output of running cleaning and optional chunked LLM processing on already-transcribed segments
/// (used by offline re-transcription of saved recordings).
#[derive(Debug, Clone)]
pub struct RetranscribeOutcome {
    pub raw_text: String,
    pub final_text: String,
    pub clean_ms: u64,
    pub llm_ms: Option<u64>,
    pub token_usage: Option<TokenUsage>,
}

/// Runs the exact same cleaning, chunked correction, or mode language-model pass on transcribed
/// segments without duplicating pipeline rules in callers.
#[allow(clippy::too_many_arguments)]
pub fn process_for_retranscribe(
    segments: &[TranscriptSegment],
    recognition: &AsrOptions,
    fillers: Option<&FillerLists>,
    chinese_script: Option<ChineseScript>,
    terms: &[Term],
    llm: Option<&Arc<dyn LlmEngine>>,
    correction_req: Option<&CorrectionRequest>,
    mode_req: Option<&ModeRequest>,
    cancel: &CancelToken,
) -> AppResult<RetranscribeOutcome> {
    let clean_started = Instant::now();
    let cleaned = clean(segments, recognition, fillers, chinese_script, terms);
    let clean_ms = elapsed_ms(clean_started);
    if cleaned.is_empty() {
        return Ok(RetranscribeOutcome {
            raw_text: String::new(),
            final_text: String::new(),
            clean_ms,
            llm_ms: None,
            token_usage: None,
        });
    }

    if let Some(mode_request) = mode_req
        && mode_request.mode.llm.is_some()
    {
        if is_chunkable_mode(mode_request) {
            let outcome = run_chunked_mode(
                llm,
                &cleaned,
                segments,
                mode_request,
                recognition,
                terms,
                cancel,
                || {},
            )?;
            return Ok(RetranscribeOutcome {
                raw_text: cleaned,
                final_text: outcome.text,
                clean_ms,
                llm_ms: outcome.llm_ms,
                token_usage: outcome.token_usage,
            });
        }
        let started = Instant::now();
        let result = mode::run(
            llm,
            &cleaned,
            segments,
            mode_request,
            recognition,
            terms,
            OutputTiming::AtTheEnd,
            cancel,
            || {},
            None,
        )?;
        let llm_ms = result.applied.then(|| elapsed_ms(started));
        return Ok(RetranscribeOutcome {
            raw_text: cleaned,
            final_text: result.text,
            clean_ms,
            llm_ms,
            token_usage: result.token_usage,
        });
    }

    if let (Some(llm), Some(correction_request)) = (llm, correction_req) {
        let outcome =
            run_chunked_correction(llm, &cleaned, correction_request, terms, cancel, || {});
        return Ok(RetranscribeOutcome {
            raw_text: cleaned,
            final_text: outcome.text,
            clean_ms,
            llm_ms: outcome.llm_ms,
            token_usage: outcome.token_usage,
        });
    }

    Ok(RetranscribeOutcome {
        raw_text: cleaned.clone(),
        final_text: cleaned,
        clean_ms,
        llm_ms: None,
        token_usage: None,
    })
}
