//! Backend owner of local vocabulary learning review commands: listing pending candidates,
//! accepting into the personal dictionary, rejecting permanently, and clearing all learned data.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use dictation_api::{DictionaryStore, LearningStore};
use dictation_types::{
    AppError, AppResult, CandidateId, LearningCandidate, LearningStatus, Term, TermKind, TermSource,
};
use runtime::LearningConfig;
use serde::Serialize;
use storage::LearningFile;
use tauri::AppHandle;

use super::dictionary::{
    DictionaryWordView, clean_aliases, dictionary_store, next_term_id, reapply,
    run_write_and_reapply,
};
use super::problem::{Problem, internal, problem, storage};
use super::state;

/// A pending vocabulary learning candidate as sent to the desktop UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LearningCandidateView {
    pub id: String,
    pub misheard: String,
    pub canonical: String,
    pub language: Option<String>,
    /// `"llm-correction"` or `"history-edit"`.
    pub source: &'static str,
    pub count: u32,
    pub first_seen_at: u64,
    pub last_seen_at: u64,
    pub history_id: Option<String>,
}

impl From<&LearningCandidate> for LearningCandidateView {
    fn from(candidate: &LearningCandidate) -> Self {
        Self {
            id: candidate.id.as_str().to_owned(),
            misheard: candidate.misheard.clone(),
            canonical: candidate.canonical.clone(),
            language: candidate.language.as_ref().map(|lang| lang.code()),
            source: candidate.source.as_str(),
            count: candidate.count,
            first_seen_at: candidate.first_seen_ms,
            last_seen_at: candidate.last_seen_ms,
            history_id: candidate
                .history_id
                .as_ref()
                .map(|id| id.as_str().to_owned()),
        }
    }
}

/// Snapshot of pending review items and overall learning record count.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LearningStateView {
    pub pending: Vec<LearningCandidateView>,
    /// Stored learning records across all statuses, so the UI knows when clearing learning data
    /// has anything to remove even if nothing is currently pending.
    pub total_records: usize,
}

pub(crate) fn current_time_ms() -> u64 {
    u64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis(),
    )
    .unwrap_or(u64::MAX)
}

pub(crate) fn list_state(
    store: &dyn LearningStore,
    config: &LearningConfig,
    now_ms: u64,
) -> AppResult<LearningStateView> {
    let _ = runtime::expire_pending(store, config, now_ms)?;
    let pending = store
        .list(Some(LearningStatus::Pending))?
        .iter()
        .map(LearningCandidateView::from)
        .collect();
    let total_records = store.count_all()?;
    Ok(LearningStateView {
        pending,
        total_records,
    })
}

/// Promotes a pending candidate into the personal dictionary as a learned term (or merges its
/// misheard spelling as an alias on an existing matching term) and records the accepted status.
///
/// Refuses to merge when `misheard` already exists as another dictionary entry's canonical
/// spelling so an intended word is never silently rewritten into another term.
pub(crate) fn accept_candidate(
    learning: &dyn LearningStore,
    dictionary: &dyn DictionaryStore,
    id: &str,
) -> AppResult<DictionaryWordView> {
    let candidate_id = CandidateId::try_new(id)?;
    let Some(candidate) = learning.get(&candidate_id)? else {
        return Err(AppError::not_found(format!(
            "learning candidate '{id}' was not found"
        )));
    };
    if candidate.status != LearningStatus::Pending {
        return Err(AppError::validation(format!(
            "learning candidate '{id}' is not pending review"
        )));
    }

    let wanted = text::fold_case(&candidate.canonical);
    let misheard_folded = text::fold_case(&candidate.misheard);
    let terms = dictionary.list_terms()?;
    if terms.iter().any(|term| {
        let canonical_folded = text::fold_case(&term.canonical);
        canonical_folded == misheard_folded && canonical_folded != wanted
    }) {
        return Err(AppError::already_exists(
            "cannot merge learning candidate alias because it already exists as a dictionary entry",
        ));
    }

    let existing = terms
        .into_iter()
        .find(|term| text::fold_case(&term.canonical) == wanted);

    let (saved, mark_accepted) = match existing {
        Some(mut term) => {
            let before_folded: HashSet<String> = term
                .aliases
                .iter()
                .map(|alias| text::fold_case(alias))
                .collect();
            let mut aliases = term.aliases.clone();
            aliases.push(candidate.misheard.clone());
            let merged = clean_aliases(&term.canonical, &aliases);
            let added_alias = merged
                .iter()
                .any(|alias| !before_folded.contains(&text::fold_case(alias)));
            if term.source == TermSource::Manual && !added_alias {
                (term, false)
            } else {
                term.aliases = merged;
                dictionary.upsert_term(term.clone())?;
                (term, true)
            }
        }
        None => {
            let aliases = clean_aliases(
                &candidate.canonical,
                std::slice::from_ref(&candidate.misheard),
            );
            let term = Term::new(
                next_term_id(),
                candidate.canonical.clone(),
                TermKind::Word,
                candidate.language.clone(),
            )?
            .with_source(TermSource::Learned)
            .with_aliases(aliases);
            dictionary.upsert_term(term.clone())?;
            (term, true)
        }
    };

    let next_status = if mark_accepted {
        LearningStatus::Accepted
    } else {
        LearningStatus::Expired
    };
    learning.set_status(&candidate.id, next_status)?;
    Ok(DictionaryWordView::from(&saved))
}

pub(crate) fn reject_candidate(learning: &dyn LearningStore, id: &str) -> AppResult<()> {
    let candidate_id = CandidateId::try_new(id)?;
    let Some(candidate) = learning.get(&candidate_id)? else {
        return Err(AppError::not_found(format!(
            "learning candidate '{id}' was not found"
        )));
    };
    if candidate.status == LearningStatus::Rejected {
        return Ok(());
    }
    learning.set_status(&candidate.id, LearningStatus::Rejected)?;
    Ok(())
}

/// Removes every learned term and every learned alias recorded as Accepted from manual terms in
/// the personal dictionary (leaving manual terms and manually added aliases intact), then clears
/// every learning observation, pending item, accepted link, and rejection record.
pub(crate) fn clear_all_learning(
    learning: &dyn LearningStore,
    dictionary: &dyn DictionaryStore,
) -> AppResult<usize> {
    let mut accepted_by_canonical: HashMap<String, HashSet<String>> = HashMap::new();
    for candidate in learning.list(Some(LearningStatus::Accepted))? {
        accepted_by_canonical
            .entry(text::fold_case(&candidate.canonical))
            .or_default()
            .insert(text::fold_case(&candidate.misheard));
    }

    let mut changed_terms = 0usize;
    for mut term in dictionary.list_terms()? {
        if term.source == TermSource::Learned {
            if dictionary.remove_term(&term.id)? {
                changed_terms += 1;
            }
            continue;
        }
        if let Some(to_remove) = accepted_by_canonical.get(&text::fold_case(&term.canonical)) {
            let before_len = term.aliases.len();
            term.aliases
                .retain(|alias| !to_remove.contains(&text::fold_case(alias)));
            if term.aliases.len() != before_len {
                dictionary.upsert_term(term)?;
                changed_terms += 1;
            }
        }
    }
    learning.clear()?;
    Ok(changed_terms)
}

fn learning_store(app: &AppHandle) -> Result<Arc<LearningFile>, Problem> {
    state(app)?
        .learning
        .clone()
        .ok_or_else(|| storage("the learning store could not be opened"))
}

#[tauri::command]
pub(crate) async fn list_learning_state(app: AppHandle) -> Result<LearningStateView, Problem> {
    let store = learning_store(&app)?;
    let config = state(&app)?.learning_config.clone();
    tauri::async_runtime::spawn_blocking(move || {
        list_state(&*store, &config, current_time_ms()).map_err(problem)
    })
    .await
    .map_err(internal)?
}

#[tauri::command]
pub(crate) async fn accept_learning_candidate(
    app: AppHandle,
    id: String,
) -> Result<DictionaryWordView, Problem> {
    let learning = learning_store(&app)?;
    let dictionary = dictionary_store(&app)?;
    run_write_and_reapply(
        move || accept_candidate(&*learning, &*dictionary, &id),
        |_| true,
        || reapply(&app),
    )
    .await
}

#[tauri::command]
pub(crate) async fn reject_learning_candidate(app: AppHandle, id: String) -> Result<(), Problem> {
    let learning = learning_store(&app)?;
    tauri::async_runtime::spawn_blocking(move || reject_candidate(&*learning, &id).map_err(problem))
        .await
        .map_err(internal)?
}

#[tauri::command]
pub(crate) async fn clear_learning_data(app: AppHandle) -> Result<(), Problem> {
    let learning = learning_store(&app)?;
    let dictionary = dictionary_store(&app)?;
    run_write_and_reapply(
        move || clear_all_learning(&*learning, &*dictionary),
        |changed_terms| *changed_terms > 0,
        || reapply(&app),
    )
    .await?;
    Ok(())
}

#[cfg(test)]
#[path = "learning_tests.rs"]
mod tests;
