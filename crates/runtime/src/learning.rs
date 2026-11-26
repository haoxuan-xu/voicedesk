use dictation_api::LearningStore;
use dictation_types::{
    AppResult, HistoryId, InjectionWarning, Language, Languages, LearningCandidate,
    LearningObservation, LearningSource, PasteRead, Term, Transcript,
};
use pipeline::DictationOutcome;

use crate::LearningConfig;
use crate::clock::{MS_PER_SECOND, SECONDS_PER_DAY};

/// True when a completed dictation outcome is safe and eligible for Signal A learning.
///
/// Refuses to learn when correction did not run, nothing was inserted, insertion fell back to the
/// clipboard, a paste went unread (`PasteRead::Unread`), or the platform reported secure input /
/// password field focus.
pub fn learning_outcome_eligible(
    outcome: &DictationOutcome,
    live_warning: Option<InjectionWarning>,
) -> bool {
    if !outcome.corrected || outcome.pre_correction_text.is_none() {
        return false;
    }
    let Some(insert) = &outcome.insert else {
        return false;
    };
    if insert.fallback_to_clipboard {
        return false;
    }
    if insert.paste_read == Some(PasteRead::Unread) {
        return false;
    }
    if matches!(insert.warning, Some(InjectionWarning::SecureInputActive))
        || matches!(live_warning, Some(InjectionWarning::SecureInputActive))
    {
        return false;
    }
    true
}

/// Records Signal A observations from an accepted LLM correction on a completed dictation.
pub fn observe_correction(
    store: &dyn LearningStore,
    outcome: &DictationOutcome,
    live_warning: Option<InjectionWarning>,
    terms: &[Term],
    config: &LearningConfig,
    observed_at_ms: u64,
    history_id: Option<HistoryId>,
) -> AppResult<Vec<LearningCandidate>> {
    if !learning_outcome_eligible(outcome, live_warning) {
        return Ok(Vec::new());
    }
    let Some(before) = outcome.pre_correction_text.as_deref() else {
        return Ok(Vec::new());
    };
    let after = outcome.transcript.effective_text();
    let language = transcript_language(&outcome.transcript);
    observe_pairs(
        store,
        before,
        after,
        language,
        terms,
        config,
        LearningSource::LlmCorrection,
        1,
        config.min_distinct_days,
        observed_at_ms,
        history_id,
    )
}

/// Records Signal B observations from a user's manual edit to a history entry's final text.
///
/// Callers pass `None` for `languages` when the edited text is not guaranteed to be in the
/// spoken input language (for example a translation entry whose `final_text` is in the target
/// language while `transcript.languages` holds the spoken source language).
#[allow(clippy::too_many_arguments)]
pub fn observe_history_edit(
    store: &dyn LearningStore,
    before: &str,
    after: &str,
    languages: Option<&Languages>,
    terms: &[Term],
    config: &LearningConfig,
    observed_at_ms: u64,
    history_id: Option<HistoryId>,
) -> AppResult<Vec<LearningCandidate>> {
    let language = languages.and_then(single_language);
    observe_pairs(
        store,
        before,
        after,
        language,
        terms,
        config,
        LearningSource::HistoryEdit,
        config.history_edit_weight,
        config.history_edit_min_distinct_days,
        observed_at_ms,
        history_id,
    )
}

/// Expires observing and pending learning candidates older than `config.pending_expiry_days` as
/// of `now_ms`.
pub fn expire_pending(
    store: &dyn LearningStore,
    config: &LearningConfig,
    now_ms: u64,
) -> AppResult<usize> {
    let retention_ms = u64::from(config.pending_expiry_days) * SECONDS_PER_DAY * MS_PER_SECOND;
    store.expire_pending(now_ms.saturating_sub(retention_ms))
}

#[allow(clippy::too_many_arguments)]
fn observe_pairs(
    store: &dyn LearningStore,
    before: &str,
    after: &str,
    language: Option<Language>,
    terms: &[Term],
    config: &LearningConfig,
    source: LearningSource,
    weight: u32,
    min_distinct_days: u32,
    observed_at_ms: u64,
    history_id: Option<HistoryId>,
) -> AppResult<Vec<LearningCandidate>> {
    let pairs = text::extract_learning_pairs(before, after, &config.diff_config());
    if pairs.is_empty() {
        return Ok(Vec::new());
    }
    let mut recorded = Vec::new();
    for pair in pairs {
        if is_already_covered(terms, &pair.misheard, &pair.canonical) {
            continue;
        }
        let candidate = store.record_observation(LearningObservation {
            misheard: pair.misheard,
            canonical: pair.canonical,
            language: language.clone(),
            source,
            weight,
            min_occurrences: config.min_occurrences,
            min_distinct_days,
            observed_at_ms,
            history_id: history_id.clone(),
        })?;
        recorded.push(candidate);
    }
    Ok(recorded)
}

fn is_already_covered(terms: &[Term], misheard: &str, canonical: &str) -> bool {
    terms
        .iter()
        .any(|term| text::restore_spelling(term, misheard) == Some(canonical))
}

fn transcript_language(transcript: &Transcript) -> Option<Language> {
    text::dominant_language(transcript).or_else(|| single_language(&transcript.languages))
}

fn single_language(languages: &Languages) -> Option<Language> {
    match languages.as_slice() {
        [only] => Some(only.clone()),
        _ => None,
    }
}
