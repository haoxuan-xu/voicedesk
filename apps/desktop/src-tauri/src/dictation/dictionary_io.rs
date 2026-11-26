//! Batch dictionary import preview/confirm staging, non-destructive duplicate merge rules,
//! transactional commits, and native-dialog Tauri commands for import/export.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::PoisonError;
use std::sync::atomic::{AtomicU64, Ordering};

use dictation_api::DictionaryStore;
use dictation_types::{AppError, AppResult, Language, Term, TermKind};
use serde::Serialize;
use storage::DictionaryFile;
use tauri::AppHandle;

use super::dictionary::{
    clean_aliases, dictionary_store, next_term_id, reapply, run_write_and_reapply,
};
use super::dictionary_format::{
    DictionaryFileFormat, ImportFileRejectReason, ImportFormatError, ParsedImportTerm,
    decode_utf8_text, detect_format, format_export, parse_import_text,
};
use super::file_dialog::{ensure_file_extension, pick_open_file, pick_save_path};
use super::problem::{Problem, internal, problem};
use super::state;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ImportPreviewEntry {
    pub line: usize,
    pub canonical: String,
    pub aliases: Vec<String>,
    pub language: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DictionaryImportPreview {
    pub token: String,
    pub file_name: String,
    pub format: DictionaryFileFormat,
    pub total_rows: usize,
    pub new_count: usize,
    pub duplicate_count: usize,
    pub merged_count: usize,
    pub error_count: usize,
    pub first_entry: Option<ImportPreviewEntry>,
    pub errors: Vec<ImportFormatError>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum DictionaryImportPickResult {
    Cancelled,
    Rejected { reason: ImportFileRejectReason },
    Ready { preview: DictionaryImportPreview },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DictionaryImportOutcome {
    pub added_count: usize,
    pub merged_count: usize,
    pub duplicate_count: usize,
}

#[derive(Debug, Clone)]
pub(crate) struct PendingDictionaryImport {
    pub token: String,
    pub terms: Vec<ParsedImportTerm>,
}

pub(crate) struct PlannedImport {
    pub new_count: usize,
    pub duplicate_count: usize,
    pub merged_count: usize,
    pub to_write: Vec<Term>,
}

fn next_import_token() -> String {
    static SEQ: AtomicU64 = AtomicU64::new(1);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    format!("dict-import-{seq}")
}

/// Appends new unique aliases and fills an unset language on `target` without ever overwriting
/// its canonical spelling, source, existing aliases, or existing language tag.
fn merge_into_term(target: &mut Term, incoming: &ParsedImportTerm) -> bool {
    let mut changed = false;
    let canonical_folded = text::fold_case(&target.canonical);
    let mut seen: HashSet<String> = target
        .aliases
        .iter()
        .map(|alias| text::fold_case(alias))
        .collect();
    for raw in &incoming.aliases {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let folded = text::fold_case(trimmed);
        if folded != canonical_folded && seen.insert(folded) {
            target.aliases.push(trimmed.to_owned());
            changed = true;
        }
    }
    if target.language.is_none()
        && let Some(language) = &incoming.language
    {
        target.language = Some(language.clone());
        changed = true;
    }
    changed
}

/// Plans additions and non-destructive duplicate merges against `existing`.
///
/// New terms are ordered oldest-first in `to_write` so SQLite's `rowid DESC` listing matches the
/// imported file order and round-trip exports preserve exact ordering.
pub(crate) fn plan_import(
    parsed_terms: &[ParsedImportTerm],
    existing: &[Term],
) -> AppResult<PlannedImport> {
    let mut existing_states: Vec<(Term, bool)> =
        existing.iter().cloned().map(|term| (term, false)).collect();
    let mut existing_index: HashMap<String, usize> = HashMap::new();
    for (idx, (term, _)) in existing_states.iter().enumerate() {
        existing_index
            .entry(text::fold_case(&term.canonical))
            .or_insert(idx);
    }

    let mut new_terms: Vec<Term> = Vec::new();
    let mut new_index: HashMap<String, usize> = HashMap::new();
    let mut duplicate_count = 0usize;

    for incoming in parsed_terms {
        let key = text::fold_case(&incoming.canonical);
        if let Some(&idx) = existing_index.get(&key) {
            duplicate_count += 1;
            let (term, changed) = &mut existing_states[idx];
            if merge_into_term(term, incoming) {
                *changed = true;
            }
        } else if let Some(&idx) = new_index.get(&key) {
            duplicate_count += 1;
            merge_into_term(&mut new_terms[idx], incoming);
        } else {
            let cleaned = clean_aliases(&incoming.canonical, &incoming.aliases);
            let term = Term::new(
                next_term_id(),
                &incoming.canonical,
                TermKind::Word,
                incoming.language.clone(),
            )?
            .with_aliases(cleaned)
            .with_source(incoming.source);
            new_index.insert(key, new_terms.len());
            new_terms.push(term);
        }
    }

    let new_count = new_terms.len();
    let mut to_write: Vec<Term> = existing_states
        .into_iter()
        .filter_map(|(term, changed)| changed.then_some(term))
        .collect();
    let merged_count = to_write.len();
    to_write.extend(new_terms.into_iter().rev());

    Ok(PlannedImport {
        new_count,
        duplicate_count,
        merged_count,
        to_write,
    })
}

pub(crate) fn prepare_import_from_path(
    path: &Path,
    existing: &[Term],
    max_import_bytes: u64,
    max_preview_errors: usize,
) -> AppResult<(DictionaryImportPickResult, Option<PendingDictionaryImport>)> {
    let Some(format) = detect_format(path) else {
        return Ok((
            DictionaryImportPickResult::Rejected {
                reason: ImportFileRejectReason::UnsupportedFormat,
            },
            None,
        ));
    };
    let metadata = fs::metadata(path)
        .map_err(|err| AppError::storage(format!("the import file could not be read: {err}")))?;
    if metadata.len() > max_import_bytes {
        return Ok((
            DictionaryImportPickResult::Rejected {
                reason: ImportFileRejectReason::FileTooLarge,
            },
            None,
        ));
    }
    let bytes = fs::read(path)
        .map_err(|err| AppError::storage(format!("the import file could not be read: {err}")))?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > max_import_bytes {
        return Ok((
            DictionaryImportPickResult::Rejected {
                reason: ImportFileRejectReason::FileTooLarge,
            },
            None,
        ));
    }
    let text = match decode_utf8_text(&bytes) {
        Ok(text) => text,
        Err(reason) => return Ok((DictionaryImportPickResult::Rejected { reason }, None)),
    };
    let parsed = parse_import_text(format, text);
    let plan = plan_import(&parsed.terms, existing)?;
    let token = next_import_token();
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_owned();
    let first_entry = parsed.terms.first().map(|term| ImportPreviewEntry {
        line: term.line,
        canonical: term.canonical.clone(),
        aliases: term.aliases.clone(),
        language: term.language.as_ref().map(Language::code),
    });
    let error_count = parsed.errors.len();
    let errors = parsed.errors.into_iter().take(max_preview_errors).collect();
    let preview = DictionaryImportPreview {
        token: token.clone(),
        file_name,
        format,
        total_rows: parsed.total_rows,
        new_count: plan.new_count,
        duplicate_count: plan.duplicate_count,
        merged_count: plan.merged_count,
        error_count,
        first_entry,
        errors,
    };
    let pending = PendingDictionaryImport {
        token,
        terms: parsed.terms,
    };
    Ok((DictionaryImportPickResult::Ready { preview }, Some(pending)))
}

/// Re-plans against the latest dictionary contents so entries added between preview and confirm
/// are still protected, then commits every addition and merge in one SQLite transaction.
pub(crate) fn commit_import(
    store: &DictionaryFile,
    parsed_terms: &[ParsedImportTerm],
) -> AppResult<DictionaryImportOutcome> {
    let existing = store.list_terms()?;
    let plan = plan_import(parsed_terms, &existing)?;
    store.upsert_terms(&plan.to_write)?;
    Ok(DictionaryImportOutcome {
        added_count: plan.new_count,
        merged_count: plan.merged_count,
        duplicate_count: plan.duplicate_count,
    })
}

pub(crate) fn write_export_file(destination: &Path, content: &str) -> AppResult<()> {
    fs::write(destination, content.as_bytes())
        .map_err(|err| AppError::storage(format!("the dictionary could not be exported: {err}")))
}

/// Writes exported dictionary text to `destination`, restoring `.txt` or `.csv` if the user
/// removed the extension in the save dialog.
pub(crate) fn export_dictionary_to(
    format: DictionaryFileFormat,
    content: &str,
    destination: PathBuf,
) -> AppResult<PathBuf> {
    let final_destination = ensure_file_extension(destination, format.extension());
    write_export_file(&final_destination, content)?;
    Ok(final_destination)
}

pub(crate) fn stage_pending_import(
    slot: &std::sync::Mutex<Option<PendingDictionaryImport>>,
    pending: Option<PendingDictionaryImport>,
) {
    *slot.lock().unwrap_or_else(PoisonError::into_inner) = pending;
}

pub(crate) fn take_pending_import(
    slot: &std::sync::Mutex<Option<PendingDictionaryImport>>,
    token: &str,
) -> AppResult<PendingDictionaryImport> {
    let mut guard = slot.lock().unwrap_or_else(PoisonError::into_inner);
    match guard.take() {
        Some(pending) if pending.token == token => Ok(pending),
        other => {
            *guard = other;
            Err(AppError::not_found(
                "the dictionary import preview has expired",
            ))
        }
    }
}

pub(crate) fn cancel_pending_import(
    slot: &std::sync::Mutex<Option<PendingDictionaryImport>>,
    token: &str,
) {
    let mut guard = slot.lock().unwrap_or_else(PoisonError::into_inner);
    if guard.as_ref().is_some_and(|pending| pending.token == token) {
        *guard = None;
    }
}

/// Prompts with a native Open File dialog, validates and parses the chosen TXT/CSV file, and
/// stages the parsed entries under an opaque token for [`confirm_dictionary_import`].
#[tauri::command]
pub(crate) async fn preview_dictionary_import(
    app: AppHandle,
    window: tauri::WebviewWindow,
    title: String,
    filter_name: String,
) -> Result<DictionaryImportPickResult, Problem> {
    let store = dictionary_store(&app)?;
    let Some(path) = pick_open_file(&app, &window, &title, &filter_name, &["txt", "csv"]).await?
    else {
        return Ok(DictionaryImportPickResult::Cancelled);
    };
    let limits = crate::app_config().dictionary;
    let (result, pending) = tauri::async_runtime::spawn_blocking(move || {
        let existing = store.list_terms().map_err(problem)?;
        prepare_import_from_path(
            &path,
            &existing,
            limits.max_import_bytes,
            limits.max_preview_errors,
        )
        .map_err(problem)
    })
    .await
    .map_err(internal)??;
    stage_pending_import(&state(&app)?.pending_dictionary_import, pending);
    Ok(result)
}

#[tauri::command]
pub(crate) async fn confirm_dictionary_import(
    app: AppHandle,
    token: String,
) -> Result<DictionaryImportOutcome, Problem> {
    let store = dictionary_store(&app)?;
    let pending =
        take_pending_import(&state(&app)?.pending_dictionary_import, &token).map_err(problem)?;
    run_write_and_reapply(
        move || commit_import(&store, &pending.terms),
        |outcome| outcome.added_count > 0 || outcome.merged_count > 0,
        || reapply(&app),
    )
    .await
}

#[tauri::command]
pub(crate) fn cancel_dictionary_import(app: AppHandle, token: String) -> Result<(), Problem> {
    cancel_pending_import(&state(&app)?.pending_dictionary_import, &token);
    Ok(())
}

/// Prompts with a native Save As dialog and exports the personal dictionary as UTF-8 TXT or CSV.
/// Returns `false` when the user cancels the dialog.
#[tauri::command]
pub(crate) async fn export_dictionary(
    app: AppHandle,
    window: tauri::WebviewWindow,
    format: DictionaryFileFormat,
    title: String,
    default_name: String,
    filter_name: String,
) -> Result<bool, Problem> {
    let store = dictionary_store(&app)?;
    let content = tauri::async_runtime::spawn_blocking(move || {
        let terms = store.list_terms().map_err(problem)?;
        if terms.is_empty() {
            return Err(problem(AppError::validation(
                "there are no dictionary entries to export",
            )));
        }
        Ok(format_export(format, &terms))
    })
    .await
    .map_err(internal)??;
    let Some(destination) = pick_save_path(
        &app,
        &window,
        &title,
        &default_name,
        &filter_name,
        Some(format.extension()),
    )
    .await?
    else {
        return Ok(false);
    };
    tauri::async_runtime::spawn_blocking(move || {
        export_dictionary_to(format, &content, destination)
            .map(|_| ())
            .map_err(problem)
    })
    .await
    .map_err(internal)??;
    Ok(true)
}

#[cfg(test)]
#[path = "dictionary_io_tests.rs"]
mod tests;
