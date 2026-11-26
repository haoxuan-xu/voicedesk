//! Single-entry and batch-archive export for dictation history.

#[cfg(test)]
mod mp3_tests;
#[cfg(test)]
mod tests;
mod time;

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, BufWriter, Seek, Write};
use std::path::{Path, PathBuf};

use dictation_api::HistoryStore;
use dictation_types::{AppError, AppResult, ErrorKind, HistoryEntry, HistoryId};
use serde::Deserialize;
use tauri::AppHandle;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipWriter};

use super::file_dialog::{ensure_file_extension, ensure_file_name_extension, pick_save_path};
use super::history::{history, recordings_dir, resolve_entry_recording, resolve_recording_path};
use super::problem::{Problem, internal, problem};
use super::saved::{ASK_MODE_ID, TRANSLATE_MODE_ID};
use time::archive_entry_datetime;

const TEXT_EXTENSION: &str = "txt";
const ARCHIVE_EXTENSION: &str = "zip";
const ENTRY_PREFIX: &str = "voicedeck-";

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ArchiveEntryRequest {
    pub(crate) id: String,
    pub(crate) timestamp: String,
}

#[derive(Debug, Clone)]
pub(crate) struct PreparedRecordingExport {
    pub(crate) source: PathBuf,
    pub(crate) suggested_name: String,
    pub(crate) extension: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct PreparedArchiveAudio {
    pub(crate) archive_name: String,
    pub(crate) source_path: PathBuf,
}

#[derive(Debug, Clone)]
pub(crate) struct PreparedArchiveEntry {
    pub(crate) text_file_name: String,
    pub(crate) text_content: String,
    pub(crate) modified: DateTime,
    pub(crate) audio: Option<PreparedArchiveAudio>,
}

pub(crate) fn copy_recording_to(source: &Path, destination: &Path) -> AppResult<()> {
    if fs::canonicalize(destination).ok().as_deref() == Some(source) {
        return Ok(());
    }
    fs::copy(source, destination)
        .map_err(|err| AppError::storage(format!("the recording could not be exported: {err}")))?;
    Ok(())
}

pub(crate) fn write_text_export(destination: &Path, content: &str) -> AppResult<()> {
    fs::write(destination, content.as_bytes())
        .map_err(|err| AppError::storage(format!("the text could not be exported: {err}")))
}

/// Pairs the suggested file name with the actual extension of `source`, avoiding duplicate suffixes.
pub(crate) fn suggested_audio_filename(
    default_name: &str,
    source: &Path,
) -> (String, Option<String>) {
    let base = default_name.trim();
    let ext = source
        .extension()
        .and_then(|value| value.to_str())
        .filter(|value| !value.is_empty())
        .map(ToOwned::to_owned);
    let Some(ext) = ext else {
        return (base.to_owned(), None);
    };
    (ensure_file_name_extension(base, &ext), Some(ext))
}

/// Resolves and validates one recording before opening the Save As dialog.
pub(crate) fn prepare_recording_export(
    recordings_dir: &Path,
    history: &dyn HistoryStore,
    id: &HistoryId,
    default_name: &str,
) -> AppResult<PreparedRecordingExport> {
    let source = resolve_entry_recording(recordings_dir, history, id)?;
    let (suggested_name, extension) = suggested_audio_filename(default_name, &source);
    Ok(PreparedRecordingExport {
        source,
        suggested_name,
        extension,
    })
}

/// Copies a prepared recording to `destination`, restoring its extension if absent.
pub(crate) fn write_recording_export(
    prepared: &PreparedRecordingExport,
    destination: PathBuf,
) -> AppResult<PathBuf> {
    let final_destination = match prepared.extension.as_deref() {
        Some(ext) => ensure_file_extension(destination, ext),
        None => destination,
    };
    copy_recording_to(&prepared.source, &final_destination)?;
    Ok(final_destination)
}

/// Writes UTF-8 text to `destination`, restoring `.txt` if the user removed the extension.
pub(crate) fn export_single_text(content: &str, destination: PathBuf) -> AppResult<PathBuf> {
    if content.is_empty() {
        return Err(AppError::validation("there is no text to export"));
    }
    let final_destination = ensure_file_extension(destination, TEXT_EXTENSION);
    write_text_export(&final_destination, content)?;
    Ok(final_destination)
}

fn format_original_line(template: &str, original: &str) -> String {
    if template.contains("{text}") {
        template.replace("{text}", original)
    } else if template.trim().is_empty() {
        original.to_owned()
    } else {
        format!("{template}{original}")
    }
}

/// Formats one history entry's UTF-8 text file for a batch archive, including both the translated
/// text and the original recognised speech on translation entries, and both question and answer
/// on ask entries.
pub(crate) fn format_entry_text_for_archive(
    entry: &HistoryEntry,
    original_template: &str,
) -> String {
    let text = entry.transcript.effective_text();
    let raw = entry.transcript.raw_text.trim();
    if entry.mode_id.as_str() == ASK_MODE_ID {
        let answer = entry
            .transcript
            .final_text
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty());
        if entry.inserted
            && !raw.is_empty()
            && let Some(answer) = answer
        {
            return format!("{raw}\n\n{answer}\n");
        }
        return format!("{text}\n");
    }
    let include_original =
        entry.mode_id.as_str() == TRANSLATE_MODE_ID && !raw.is_empty() && raw != text.trim();
    if include_original {
        let original_line = format_original_line(original_template, raw);
        format!("{text}\n{original_line}\n")
    } else {
        format!("{text}\n")
    }
}

fn sanitize_timestamp(timestamp: &str, fallback_ms: u64) -> String {
    let cleaned: String = timestamp
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric() || *ch == '-' || *ch == '_')
        .collect();
    let trimmed = cleaned.trim_matches(['-', '_']);
    if trimmed.is_empty() {
        fallback_ms.to_string()
    } else {
        trimmed.to_owned()
    }
}

fn unique_stem(base: &str, used: &mut HashSet<String>) -> String {
    if used.insert(base.to_owned()) {
        return base.to_owned();
    }
    let mut suffix = 2usize;
    loop {
        let candidate = format!("{base}-{suffix}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
        suffix += 1;
    }
}

/// Validates and plans every file that will go into the batch ZIP archive, resolving recordings
/// strictly inside `recordings_dir` and deduplicating same-second filenames.
pub(crate) fn prepare_history_archive(
    recordings_dir: &Path,
    history: &dyn HistoryStore,
    items: &[ArchiveEntryRequest],
    original_template: &str,
) -> AppResult<Vec<PreparedArchiveEntry>> {
    if items.is_empty() {
        return Err(AppError::validation(
            "there are no history entries to export",
        ));
    }

    let mut seen_ids = HashSet::new();
    let mut loaded: Vec<(HistoryEntry, String)> = Vec::new();
    for item in items {
        if !seen_ids.insert(item.id.as_str()) {
            continue;
        }
        let history_id = HistoryId::new(&item.id);
        if let Some(entry) = history.get(&history_id)? {
            loaded.push((entry, item.timestamp.clone()));
        }
    }
    if loaded.is_empty() {
        return Err(AppError::not_found(
            "no selected history entries could be found",
        ));
    }

    loaded.sort_by(|(left, _), (right, _)| {
        left.created_at_ms
            .cmp(&right.created_at_ms)
            .then_with(|| left.id.as_str().cmp(right.id.as_str()))
    });

    let mut used_stems = HashSet::new();
    let mut prepared = Vec::with_capacity(loaded.len());
    for (entry, raw_timestamp) in loaded {
        let ts = sanitize_timestamp(&raw_timestamp, entry.created_at_ms);
        let stem = unique_stem(&format!("{ENTRY_PREFIX}{ts}"), &mut used_stems);
        let text_file_name = format!("{stem}.{TEXT_EXTENSION}");
        let text_content = format_entry_text_for_archive(&entry, original_template);
        let modified = archive_entry_datetime(&raw_timestamp);

        let audio = match entry.audio_path.as_deref() {
            Some(audio_path) => match resolve_recording_path(recordings_dir, audio_path) {
                Ok(source_path) => {
                    let archive_name = match source_path
                        .extension()
                        .and_then(|value| value.to_str())
                        .filter(|value| !value.is_empty())
                    {
                        Some(ext) => format!("{stem}.{ext}"),
                        None => stem.clone(),
                    };
                    Some(PreparedArchiveAudio {
                        archive_name,
                        source_path,
                    })
                }
                Err(err) if err.kind == ErrorKind::NotFound => {
                    log::warn!(
                        "Skipping missing recording during batch export for {}: {err}",
                        entry.id
                    );
                    None
                }
                Err(err) => return Err(err),
            },
            None => None,
        };

        prepared.push(PreparedArchiveEntry {
            text_file_name,
            text_content,
            modified,
            audio,
        });
    }

    Ok(prepared)
}

fn zip_storage_error(err: zip::result::ZipError) -> AppError {
    AppError::storage(format!("the export archive could not be written: {err}"))
}

fn io_storage_error(err: io::Error) -> AppError {
    AppError::storage(format!("the export archive could not be written: {err}"))
}

fn write_zip_entries<W: Write + Seek>(
    writer: W,
    entries: &[PreparedArchiveEntry],
) -> AppResult<()> {
    let mut archive = ZipWriter::new(writer);
    for entry in entries {
        let options = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .last_modified_time(entry.modified);
        archive
            .start_file(&entry.text_file_name, options)
            .map_err(zip_storage_error)?;
        archive
            .write_all(entry.text_content.as_bytes())
            .map_err(io_storage_error)?;
        if let Some(audio) = &entry.audio {
            archive
                .start_file(&audio.archive_name, options)
                .map_err(zip_storage_error)?;
            let mut source = File::open(&audio.source_path).map_err(|err| {
                AppError::storage(format!("the recording could not be read: {err}"))
            })?;
            io::copy(&mut source, &mut archive).map_err(io_storage_error)?;
        }
    }
    let mut inner = archive.finish().map_err(zip_storage_error)?;
    inner.flush().map_err(io_storage_error)?;
    Ok(())
}

/// Writes a planned batch archive to `destination`, restoring `.zip` if the user removed it.
pub(crate) fn write_history_archive(
    entries: &[PreparedArchiveEntry],
    destination: PathBuf,
) -> AppResult<PathBuf> {
    if entries.is_empty() {
        return Err(AppError::validation(
            "there are no history entries to export",
        ));
    }
    let final_destination = ensure_file_extension(destination, ARCHIVE_EXTENSION);
    let file = File::create(&final_destination).map_err(|err| {
        AppError::storage(format!("the export archive could not be created: {err}"))
    })?;
    if let Err(err) = write_zip_entries(BufWriter::new(file), entries) {
        let _ = fs::remove_file(&final_destination);
        return Err(err);
    }
    Ok(final_destination)
}

/// Prompts with a native Save As dialog and copies one validated recording only to the chosen file.
/// Returns `false` when the user cancels the dialog.
#[tauri::command]
pub(crate) async fn export_history_audio(
    app: AppHandle,
    window: tauri::WebviewWindow,
    id: String,
    title: String,
    default_name: String,
    filter_name: String,
) -> Result<bool, Problem> {
    let history = history(&app)?;
    let dir = recordings_dir(&app)?;
    let prepared = tauri::async_runtime::spawn_blocking(move || {
        prepare_recording_export(&dir, &*history, &HistoryId::new(id), &default_name)
            .map_err(problem)
    })
    .await
    .map_err(internal)??;
    let Some(destination) = pick_save_path(
        &app,
        &window,
        &title,
        &prepared.suggested_name,
        &filter_name,
        prepared.extension.as_deref(),
    )
    .await?
    else {
        return Ok(false);
    };
    tauri::async_runtime::spawn_blocking(move || {
        write_recording_export(&prepared, destination)
            .map(|_| ())
            .map_err(problem)
    })
    .await
    .map_err(internal)??;
    Ok(true)
}

/// Prompts with a native Save As dialog and writes UTF-8 text only to the chosen file.
/// Returns `false` when the user cancels the dialog.
#[tauri::command]
pub(crate) async fn export_history_text(
    app: AppHandle,
    window: tauri::WebviewWindow,
    title: String,
    default_name: String,
    filter_name: String,
    content: String,
) -> Result<bool, Problem> {
    if content.is_empty() {
        return Err(problem(AppError::validation("there is no text to export")));
    }
    let Some(destination) = pick_save_path(
        &app,
        &window,
        &title,
        &default_name,
        &filter_name,
        Some(TEXT_EXTENSION),
    )
    .await?
    else {
        return Ok(false);
    };
    tauri::async_runtime::spawn_blocking(move || {
        export_single_text(&content, destination)
            .map(|_| ())
            .map_err(problem)
    })
    .await
    .map_err(internal)??;
    Ok(true)
}

/// Prompts with a native Save As dialog and writes one `.zip` archive containing each selected
/// entry's UTF-8 text file and, when present, its matching recording file.
/// Returns `false` when the user cancels the dialog.
#[tauri::command]
pub(crate) async fn export_history_archive(
    app: AppHandle,
    window: tauri::WebviewWindow,
    items: Vec<ArchiveEntryRequest>,
    title: String,
    default_name: String,
    filter_name: String,
    original_template: String,
) -> Result<bool, Problem> {
    let history = history(&app)?;
    let dir = recordings_dir(&app)?;
    let prepared = tauri::async_runtime::spawn_blocking(move || {
        prepare_history_archive(&dir, &*history, &items, &original_template).map_err(problem)
    })
    .await
    .map_err(internal)??;
    let Some(destination) = pick_save_path(
        &app,
        &window,
        &title,
        &default_name,
        &filter_name,
        Some(ARCHIVE_EXTENSION),
    )
    .await?
    else {
        return Ok(false);
    };
    tauri::async_runtime::spawn_blocking(move || {
        write_history_archive(&prepared, destination)
            .map(|_| ())
            .map_err(problem)
    })
    .await
    .map_err(internal)??;
    Ok(true)
}
