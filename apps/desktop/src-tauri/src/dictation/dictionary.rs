//! Backend owner of the personal dictionary: SQLite persistence, one-time migration from the
//! legacy `dictionary.json` store file, and Tauri commands for the desktop UI.

use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use dictation_api::{DictionaryStore, LearningStore};
use dictation_types::{AppError, AppResult, Language, Term, TermId, TermKind, TermSource};
use serde::Serialize;
use serde_json::Value;
use storage::DictionaryFile;
use tauri::AppHandle;

use super::problem::{Problem, internal, problem, storage};
use super::saved::SavedDictation;
use super::{load_for_dictation, state};

pub(crate) const LEGACY_DICTIONARY_FILE: &str = "dictionary.json";
const LEGACY_MIGRATION_KEY: &str = "legacy-dictionary-json-v1";

/// A personal dictionary entry as sent to the desktop UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DictionaryWordView {
    pub id: String,
    pub text: String,
    pub aliases: Vec<String>,
    pub language: Option<String>,
    /// `"manual"` or `"learned"`.
    pub source: &'static str,
}

impl From<&Term> for DictionaryWordView {
    fn from(term: &Term) -> Self {
        Self {
            id: term.id.as_str().to_owned(),
            text: term.canonical.clone(),
            aliases: term.aliases.clone(),
            language: term.language.as_ref().map(Language::code),
            source: term.source.as_str(),
        }
    }
}

pub(super) fn next_term_id() -> TermId {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    TermId::new(format!("term-{millis}-{seq}"))
}

pub(super) fn clean_aliases(canonical: &str, aliases: &[String]) -> Vec<String> {
    let canonical_folded = text::fold_case(canonical);
    let mut seen = HashSet::new();
    let mut cleaned = Vec::new();
    for raw in aliases {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let folded = text::fold_case(trimmed);
        if folded == canonical_folded || !seen.insert(folded) {
            continue;
        }
        cleaned.push(trimmed.to_owned());
    }
    cleaned
}

fn parse_legacy_words(raw_json: &str) -> AppResult<Vec<Term>> {
    let value: Value = serde_json::from_str(raw_json).map_err(|err| {
        AppError::storage(format!(
            "the legacy dictionary file is not valid JSON: {err}"
        ))
    })?;
    let Some(words) = value.get("words").and_then(Value::as_array) else {
        return Ok(Vec::new());
    };
    let mut seen = HashSet::new();
    let mut parsed = Vec::new();
    for item in words {
        let Some(object) = item.as_object() else {
            continue;
        };
        let Some(raw_text) = object.get("text").and_then(Value::as_str) else {
            continue;
        };
        let trimmed = raw_text.trim();
        if trimmed.is_empty() {
            continue;
        }
        let folded = text::fold_case(trimmed);
        if !seen.insert(folded) {
            continue;
        }
        let source = match object.get("source").and_then(Value::as_str) {
            Some("learned") => TermSource::Learned,
            _ => TermSource::Manual,
        };
        let term = Term::new(next_term_id(), trimmed, TermKind::Word, None)?.with_source(source);
        parsed.push(term);
    }
    parsed.reverse();
    Ok(parsed)
}

/// Imports terms from the legacy plugin-store `dictionary.json` file once on startup.
///
/// The completion marker commits in the same transaction as the imported terms, so clearing the
/// dictionary later will not re-import the old file. Missing legacy files record completion with
/// zero imported entries.
pub(crate) fn migrate_legacy_json(store: &DictionaryFile, legacy_path: &Path) -> AppResult<usize> {
    store.migrate_terms_once(LEGACY_MIGRATION_KEY, || {
        let raw = match fs::read_to_string(legacy_path) {
            Ok(raw) => raw,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => {
                return Err(AppError::storage(format!(
                    "the legacy dictionary file could not be read: {err}"
                )));
            }
        };
        parse_legacy_words(&raw)
    })
}

pub(crate) fn list_words(store: &dyn DictionaryStore) -> AppResult<Vec<DictionaryWordView>> {
    let terms = store.list_terms()?;
    Ok(terms.iter().map(DictionaryWordView::from).collect())
}

pub(crate) fn add_word(
    store: &dyn DictionaryStore,
    raw_text: &str,
    aliases: &[String],
) -> AppResult<DictionaryWordView> {
    let canonical = raw_text.trim();
    if canonical.is_empty() {
        return Err(AppError::validation("term text must not be empty"));
    }
    let wanted = text::fold_case(canonical);
    if store
        .list_terms()?
        .iter()
        .any(|existing| text::fold_case(&existing.canonical) == wanted)
    {
        return Err(AppError::already_exists(
            "dictionary already contains this term",
        ));
    }
    let cleaned_aliases = clean_aliases(canonical, aliases);
    let term = Term::new(next_term_id(), canonical, TermKind::Word, None)?
        .with_aliases(cleaned_aliases)
        .with_source(TermSource::Manual);
    store.upsert_term(term.clone())?;
    Ok(DictionaryWordView::from(&term))
}

#[cfg(test)]
pub(crate) fn update_word(
    store: &dyn DictionaryStore,
    id: &str,
    raw_text: &str,
    aliases: &[String],
) -> AppResult<DictionaryWordView> {
    update_word_syncing_learning(store, None, id, raw_text, aliases)
}

pub(crate) fn update_word_syncing_learning(
    store: &dyn DictionaryStore,
    learning: Option<&dyn LearningStore>,
    id: &str,
    raw_text: &str,
    aliases: &[String],
) -> AppResult<DictionaryWordView> {
    let term_id = TermId::new(id);
    let Some(mut existing) = store.get_term(&term_id)? else {
        return Err(AppError::not_found(format!(
            "dictionary term '{id}' was not found"
        )));
    };
    let canonical = raw_text.trim();
    if canonical.is_empty() {
        return Err(AppError::validation("term text must not be empty"));
    }
    let wanted = text::fold_case(canonical);
    if store
        .list_terms()?
        .iter()
        .any(|other| other.id != existing.id && text::fold_case(&other.canonical) == wanted)
    {
        return Err(AppError::already_exists(
            "dictionary already contains this term",
        ));
    }
    let previous_canonical = existing.canonical.clone();
    let renamed = text::fold_case(&previous_canonical) != wanted;
    existing.canonical = canonical.to_owned();
    existing.aliases = clean_aliases(canonical, aliases);
    store.upsert_term(existing.clone())?;
    if renamed
        && let Some(learning) = learning
        && let Err(error) = learning.remove_accepted_for_canonical(&previous_canonical)
    {
        log::warn!(
            "Accepted learning records for renamed dictionary term '{}' could not be cleaned up (kind={}): {error}",
            existing.id,
            error.kind.code()
        );
    }
    Ok(DictionaryWordView::from(&existing))
}

#[cfg(test)]
pub(crate) fn delete_words(store: &dyn DictionaryStore, ids: &[String]) -> AppResult<usize> {
    delete_words_syncing_learning(store, None, ids)
}

pub(crate) fn delete_words_syncing_learning(
    store: &dyn DictionaryStore,
    learning: Option<&dyn LearningStore>,
    ids: &[String],
) -> AppResult<usize> {
    let mut removed = 0usize;
    let mut removed_canonicals = Vec::new();
    for id in ids {
        let term_id = TermId::new(id);
        let existing = if learning.is_some() {
            store.get_term(&term_id)?
        } else {
            None
        };
        if store.remove_term(&term_id)? {
            removed += 1;
            if let Some(term) = existing {
                removed_canonicals.push(term.canonical);
            }
        }
    }
    if let Some(learning) = learning {
        for canonical in &removed_canonicals {
            if let Err(error) = learning.remove_accepted_for_canonical(canonical) {
                log::warn!(
                    "Accepted learning records for a removed dictionary term could not be cleaned up (kind={}): {error}",
                    error.kind.code()
                );
            }
        }
    }
    Ok(removed)
}

#[cfg(test)]
pub(crate) fn clear_words(store: &dyn DictionaryStore) -> AppResult<()> {
    clear_words_syncing_learning(store, None)
}

pub(crate) fn clear_words_syncing_learning(
    store: &dyn DictionaryStore,
    learning: Option<&dyn LearningStore>,
) -> AppResult<()> {
    store.clear_terms()?;
    if let Some(learning) = learning
        && let Err(error) = learning.remove_all_accepted()
    {
        log::warn!(
            "Accepted learning records could not be cleaned up (kind={}): {error}",
            error.kind.code()
        );
    }
    Ok(())
}

/// Reapplies saved dictation settings after a committed dictionary write.
///
/// Failures while reapplying are logged rather than returned so an already-committed dictionary
/// change is not reported as failed.
pub(crate) fn reapply_if_saved<F>(saved: Option<&SavedDictation>, apply: F) -> bool
where
    F: FnOnce(&SavedDictation) -> AppResult<()>,
{
    let Some(saved) = saved else {
        return false;
    };
    match apply(saved) {
        Ok(()) => true,
        Err(error) => {
            log::warn!(
                "Saved dictation settings could not be reapplied after updating the dictionary (kind={}): {error}",
                error.kind.code()
            );
            false
        }
    }
}

pub(super) fn dictionary_store(app: &AppHandle) -> Result<Arc<DictionaryFile>, Problem> {
    state(app)?
        .dictionary
        .clone()
        .ok_or_else(|| storage("the dictionary could not be opened"))
}

pub(super) fn reapply(app: &AppHandle) {
    let Ok(dictation) = state(app) else {
        return;
    };
    let saved = load_for_dictation(app, &dictation);
    reapply_if_saved(saved.as_ref(), |saved| dictation.apply(saved));
}

/// Runs a blocking dictionary/learning write and reapplies saved settings only after the write
/// commits. Failures while reapplying never fail the committed command result.
pub(super) async fn run_write_and_reapply<T, W, R>(
    write: W,
    should_reapply: impl FnOnce(&T) -> bool,
    reapply_settings: R,
) -> Result<T, Problem>
where
    T: Send + 'static,
    W: FnOnce() -> AppResult<T> + Send + 'static,
    R: FnOnce(),
{
    let written = tauri::async_runtime::spawn_blocking(move || write().map_err(problem))
        .await
        .map_err(internal)??;
    if should_reapply(&written) {
        reapply_settings();
    }
    Ok(written)
}

#[tauri::command]
pub(crate) async fn list_dictionary(app: AppHandle) -> Result<Vec<DictionaryWordView>, Problem> {
    let store = dictionary_store(&app)?;
    tauri::async_runtime::spawn_blocking(move || list_words(&*store).map_err(problem))
        .await
        .map_err(internal)?
}

#[tauri::command]
pub(crate) async fn add_dictionary_word(
    app: AppHandle,
    text: String,
    aliases: Vec<String>,
) -> Result<DictionaryWordView, Problem> {
    let store = dictionary_store(&app)?;
    run_write_and_reapply(
        move || add_word(&*store, &text, &aliases),
        |_| true,
        || reapply(&app),
    )
    .await
}

#[tauri::command]
pub(crate) async fn update_dictionary_word(
    app: AppHandle,
    id: String,
    text: String,
    aliases: Vec<String>,
) -> Result<DictionaryWordView, Problem> {
    let store = dictionary_store(&app)?;
    let learning = state(&app)?.learning.clone();
    run_write_and_reapply(
        move || {
            update_word_syncing_learning(
                &*store,
                learning.as_deref().map(|l| l as &dyn LearningStore),
                &id,
                &text,
                &aliases,
            )
        },
        |_| true,
        || reapply(&app),
    )
    .await
}

#[tauri::command]
pub(crate) async fn delete_dictionary_words(
    app: AppHandle,
    ids: Vec<String>,
) -> Result<(), Problem> {
    let store = dictionary_store(&app)?;
    let learning = state(&app)?.learning.clone();
    run_write_and_reapply(
        move || {
            delete_words_syncing_learning(
                &*store,
                learning.as_deref().map(|l| l as &dyn LearningStore),
                &ids,
            )
        },
        |removed| *removed > 0,
        || reapply(&app),
    )
    .await?;
    Ok(())
}

#[tauri::command]
pub(crate) async fn clear_dictionary(app: AppHandle) -> Result<(), Problem> {
    let store = dictionary_store(&app)?;
    let learning = state(&app)?.learning.clone();
    run_write_and_reapply(
        move || {
            clear_words_syncing_learning(
                &*store,
                learning.as_deref().map(|l| l as &dyn LearningStore),
            )
        },
        |_| true,
        || reapply(&app),
    )
    .await
}

#[cfg(test)]
#[path = "dictionary_tests.rs"]
mod tests;
