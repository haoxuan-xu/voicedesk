//! Re-transcribes a saved history recording on demand and updates the entry in place.

use std::fs;
use std::path::Path;

use audio::decode_audio;
use dictation_api::HistoryStore;
use dictation_types::{AppError, AppResult, HistoryEntry, HistoryId, ModeId};
use runtime::RetranscribeResult;

use super::history::{history, recordings_dir, resolve_entry_recording};
use super::saved::ASK_MODE_ID;
use super::*;

const DICTATION_MODE: &str = "dictation";

/// Merges a successful re-transcription outcome into an existing history entry while preserving
/// its identity, original creation time, recording path, and audio duration.
pub(crate) fn apply_retranscribe_result(
    existing: &HistoryEntry,
    result: RetranscribeResult,
) -> HistoryEntry {
    let mut updated = existing.clone();
    updated.transcript.raw_text = result.raw_text;
    updated.transcript.final_text = Some(result.final_text);
    updated.transcript.languages = result.languages;
    updated.transcript.timings = result.timings;
    updated.character_count = updated.transcript.effective_text().chars().count();
    updated.engine = result.engine;
    updated.model = result.model;
    updated.used_fallback = result.used_fallback;
    updated.primary_failure_kind = result.primary_failure_kind;
    updated.skipped_fallbacks = result.skipped_fallbacks;
    updated.insert_method = Some("retranscribed".to_owned());
    if updated.mode_id.as_str() == ASK_MODE_ID {
        updated.inserted = true;
    }
    updated
}

pub(crate) fn retranscribe_entry_with(
    recordings_dir: &Path,
    history: &dyn HistoryStore,
    id: &str,
    run_asr: impl FnOnce(dictation_types::AudioChunk, Option<ModeId>) -> AppResult<RetranscribeResult>,
) -> AppResult<HistoryView> {
    let history_id = HistoryId::try_new(id)?;
    let existing = history
        .get(&history_id)?
        .ok_or_else(|| AppError::not_found(format!("history entry '{id}' was not found")))?;
    let path = resolve_entry_recording(recordings_dir, history, &history_id)?;
    let bytes = fs::read(&path).map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            AppError::not_found("the recording file is missing")
        } else {
            AppError::storage(format!("the recording could not be read: {err}"))
        }
    })?;
    let extension = path.extension().and_then(|ext| ext.to_str());
    let chunk = decode_audio(&bytes, extension)?;
    let mode_id = (existing.mode_id.as_str() != DICTATION_MODE).then(|| existing.mode_id.clone());
    let result = run_asr(chunk, mode_id)?;
    let latest = history
        .get(&history_id)?
        .ok_or_else(|| AppError::not_found(format!("history entry '{id}' was deleted")))?;
    if !path.is_file() {
        return Err(AppError::not_found("the recording file is missing"));
    }
    let updated = apply_retranscribe_result(&latest, result);
    history.append(updated.clone())?;
    Ok(HistoryView::from(&updated))
}

#[tauri::command]
pub(crate) async fn retranscribe_history(
    app: AppHandle,
    id: String,
) -> Result<HistoryView, Problem> {
    let store = history(&app)?;
    let dir = recordings_dir(&app)?;
    let app_handle = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        retranscribe_entry_with(&dir, &*store, &id, |chunk, mode_id| {
            let dictation = state(&app_handle)
                .map_err(|_| AppError::internal("dictation state is not initialized"))?;
            dictation.runtime.retranscribe_audio(chunk, mode_id)
        })
        .map_err(problem)
    })
    .await
    .map_err(internal)?
}

#[cfg(test)]
#[path = "history_retranscribe_tests.rs"]
mod tests;
