//! The commands that read, edit, play, export, and delete the kept dictations.

use std::fs;
use std::path::{Component, Path, PathBuf};

use dictation_api::{DictionaryStore, HistoryStore, LearningStore};
use dictation_types::{AppError, AppResult, HistoryId};
use runtime::LearningConfig;
use tauri_plugin_opener::OpenerExt;

#[cfg(test)]
pub(crate) use super::history_export::{
    copy_recording_to, suggested_audio_filename, write_text_export,
};
use super::learning::current_time_ms;
use super::saved::{ASK_MODE_ID, TRANSLATE_MODE_ID};
use super::*;

#[derive(Clone)]
pub(crate) struct HistoryStorage {
    /// `None` when the file could not be opened; dictation works without it.
    pub(crate) file: Option<Arc<HistoryFile>>,
    /// Why the file could not be opened at startup, if opening failed.
    pub(crate) open_failure: Option<Problem>,
}

impl HistoryStorage {
    pub(crate) fn open(path: &Path) -> Self {
        match HistoryFile::open(path) {
            Ok(file) => Self {
                file: Some(Arc::new(file)),
                open_failure: None,
            },
            Err(error) => {
                log::error!(
                    "The history could not be opened (kind={}): {error}",
                    error.kind.code()
                );
                Self {
                    file: None,
                    open_failure: Some(Problem::from(&error)),
                }
            }
        }
    }

    pub(crate) fn require(&self) -> Result<Arc<HistoryFile>, Problem> {
        self.file.clone().ok_or_else(|| {
            self.open_failure
                .clone()
                .unwrap_or_else(|| storage("the history could not be opened"))
        })
    }
}

pub(super) fn history(app: &AppHandle) -> Result<Arc<HistoryFile>, Problem> {
    state(app)?.history.require()
}

/// Why the history file could not be opened at startup, or nothing when it opened.
#[tauri::command]
pub(crate) fn history_failure(app: AppHandle) -> Option<Problem> {
    app.try_state::<Dictation>()
        .and_then(|dictation| dictation.history.open_failure.clone())
}

pub(super) fn recordings_dir(app: &AppHandle) -> Result<PathBuf, Problem> {
    Ok(state(app)?.recordings_dir.clone())
}

/// Resolves `audio_path` and confirms it points to a regular file strictly inside `recordings_dir`.
/// Rejects relative paths, `..` traversal, external paths, symlinks escaping the folder, and
/// non-file entries before any read or copy occurs.
pub(crate) fn resolve_recording_path(
    recordings_dir: &Path,
    audio_path: &str,
) -> AppResult<PathBuf> {
    if audio_path.trim().is_empty() {
        return Err(AppError::validation("the recording path is empty"));
    }
    let candidate = Path::new(audio_path);
    if !candidate.is_absolute()
        || candidate
            .components()
            .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(AppError::validation(
            "the recording path must stay inside the recordings directory",
        ));
    }
    let canonical_dir = match fs::canonicalize(recordings_dir) {
        Ok(dir) => dir,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            if !candidate.starts_with(recordings_dir) {
                return Err(AppError::validation(
                    "the recording path is outside the recordings directory",
                ));
            }
            return Err(AppError::not_found("the recording file is missing"));
        }
        Err(err) => {
            return Err(AppError::storage(format!(
                "the recordings directory cannot be opened: {err}"
            )));
        }
    };
    if !candidate.starts_with(recordings_dir) && !candidate.starts_with(&canonical_dir) {
        return Err(AppError::validation(
            "the recording path is outside the recordings directory",
        ));
    }
    let canonical_target = match fs::canonicalize(candidate) {
        Ok(path) => path,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(AppError::not_found("the recording file is missing"));
        }
        Err(err) => {
            return Err(AppError::storage(format!(
                "the recording path cannot be resolved: {err}"
            )));
        }
    };
    if !canonical_target.starts_with(&canonical_dir) || canonical_target == canonical_dir {
        return Err(AppError::validation(
            "the recording path resolves outside the recordings directory",
        ));
    }
    if !canonical_target.is_file() {
        return Err(AppError::validation("the recording path is not a file"));
    }
    Ok(canonical_target)
}

pub(crate) fn resolve_entry_recording(
    recordings_dir: &Path,
    history: &dyn HistoryStore,
    id: &HistoryId,
) -> AppResult<PathBuf> {
    let entry = history
        .get(id)?
        .ok_or_else(|| AppError::not_found("the history entry could not be found"))?;
    let audio_path = entry
        .audio_path
        .as_deref()
        .ok_or_else(|| AppError::not_found("this history entry has no saved recording"))?;
    resolve_recording_path(recordings_dir, audio_path)
}

pub(crate) fn read_entry_audio_bytes(
    recordings_dir: &Path,
    history: &dyn HistoryStore,
    id: &HistoryId,
) -> AppResult<Vec<u8>> {
    let path = resolve_entry_recording(recordings_dir, history, id)?;
    fs::read(&path).map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            AppError::not_found("the recording file is missing")
        } else {
            AppError::storage(format!("the recording could not be read: {err}"))
        }
    })
}

/// Updates an entry's final text and, when vocabulary learning is enabled, feeds the before/after
/// diff into the local learning store as Signal B.
#[allow(clippy::too_many_arguments)]
pub(crate) fn edit_entry_text(
    history: &dyn HistoryStore,
    learning: Option<&dyn LearningStore>,
    dictionary: Option<&dyn DictionaryStore>,
    learning_config: &LearningConfig,
    learning_enabled: bool,
    id: &str,
    new_text: &str,
    now_ms: u64,
) -> AppResult<HistoryView> {
    let history_id = HistoryId::try_new(id)?;
    let trimmed = new_text.trim();
    if trimmed.is_empty() {
        return Err(AppError::validation("history text must not be empty"));
    }
    let Some(before_entry) = history.get(&history_id)? else {
        return Err(AppError::not_found(format!(
            "history entry '{id}' was not found"
        )));
    };
    if before_entry.mode_id.as_str() == ASK_MODE_ID {
        return Err(AppError::validation("ask history entries cannot be edited"));
    }
    let before_text = before_entry.transcript.effective_text().to_owned();
    let languages = before_entry.transcript.languages.clone();
    let learning_languages =
        (before_entry.mode_id.as_str() != TRANSLATE_MODE_ID).then_some(&languages);

    let updated = history
        .update_final_text(&history_id, trimmed)?
        .ok_or_else(|| AppError::not_found(format!("history entry '{id}' was not found")))?;

    if learning_enabled
        && let Some(learning) = learning
        && before_text != trimmed
    {
        let terms = dictionary
            .and_then(|store| store.list_terms().ok())
            .unwrap_or_default();
        if let Err(error) = runtime::observe_history_edit(
            learning,
            &before_text,
            trimmed,
            learning_languages,
            &terms,
            learning_config,
            now_ms,
            Some(history_id),
        ) {
            log::warn!(
                "Could not record vocabulary learning from history edit (kind={}): {error}",
                error.kind.code()
            );
        }
    }

    Ok(HistoryView::from(&updated))
}

/// Every kept dictation, newest first. Reading the file runs off the main thread.
#[tauri::command]
pub(crate) async fn list_history(app: AppHandle) -> Result<Vec<HistoryView>, Problem> {
    let history = history(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        let entries = history
            .search(&dictation_types::HistoryQuery::default())
            .map_err(problem)?;
        Ok(entries.iter().map(HistoryView::from).collect())
    })
    .await
    .map_err(internal)?
}

#[allow(clippy::too_many_arguments)]
fn edit_entry_in_storage(
    storage: &HistoryStorage,
    learning: Option<&dyn LearningStore>,
    dictionary: Option<&dyn DictionaryStore>,
    learning_config: &LearningConfig,
    learning_enabled: bool,
    id: &str,
    new_text: &str,
    now_ms: u64,
) -> Result<HistoryView, Problem> {
    let history = storage.require()?;
    edit_entry_text(
        &*history,
        learning,
        dictionary,
        learning_config,
        learning_enabled,
        id,
        new_text,
        now_ms,
    )
    .map_err(problem)
}

#[tauri::command]
pub(crate) async fn update_history_text(
    app: AppHandle,
    id: String,
    text: String,
) -> Result<HistoryView, Problem> {
    let dictation = state(&app)?;
    let storage = dictation.history.clone();
    let learning = dictation.learning.clone();
    let dictionary = dictation.dictionary.clone();
    let learning_config = dictation.learning_config.clone();
    let learning_enabled = load(&app)
        .and_then(|saved| saved.learning_enabled)
        .unwrap_or(crate::app_config().initial_settings.learning_enabled);
    tauri::async_runtime::spawn_blocking(move || {
        edit_entry_in_storage(
            &storage,
            learning.as_deref().map(|l| l as &dyn LearningStore),
            dictionary.as_deref().map(|d| d as &dyn DictionaryStore),
            &learning_config,
            learning_enabled,
            &id,
            &text,
            current_time_ms(),
        )
    })
    .await
    .map_err(internal)?
}

#[tauri::command]
pub(crate) async fn delete_history(app: AppHandle, ids: Vec<String>) -> Result<(), Problem> {
    let history = history(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        for id in ids {
            history.delete(&HistoryId::new(id)).map_err(problem)?;
        }
        Ok(())
    })
    .await
    .map_err(internal)?
}

/// Removes all history entries and any remaining regular files inside `recordings_dir`
/// (without following symlinks outside the folder), leaving the directory itself in place.
pub(crate) fn clear_history_and_recordings(
    history: &dyn HistoryStore,
    recordings_dir: &Path,
) -> AppResult<usize> {
    if let Err(error) = history.clear() {
        log::error!(
            target: "voicedeck::history",
            "Could not clear history database (kind={}): {error}",
            error.kind.code()
        );
        return Err(error);
    }
    let entries = match fs::read_dir(recordings_dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            log::info!(target: "voicedeck::history", "Cleared dictation history (recordings folder absent)");
            return Ok(0);
        }
        Err(err) => {
            log::error!(
                target: "voicedeck::history",
                "Could not read recordings directory {}: {err}",
                recordings_dir.display()
            );
            return Err(AppError::storage(format!(
                "the recordings directory could not be read: {err}"
            )));
        }
    };
    let mut removed = 0usize;
    for entry in entries {
        let entry = entry.map_err(|err| {
            log::error!(
                target: "voicedeck::history",
                "Could not inspect an entry in recordings directory {}: {err}",
                recordings_dir.display()
            );
            AppError::storage(format!("the recordings directory could not be read: {err}"))
        })?;
        let path = entry.path();
        let metadata = match fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => continue,
            Err(err) => {
                log::error!(
                    target: "voicedeck::history",
                    "Could not inspect recording file {}: {err}",
                    path.display()
                );
                return Err(AppError::storage(format!(
                    "the recording file could not be deleted: {err}"
                )));
            }
        };
        if metadata.file_type().is_file() {
            let is_active_staging = path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|name| {
                    name.starts_with(audio::STAGING_PREFIX) && name.ends_with(audio::STAGING_SUFFIX)
                });
            if is_active_staging {
                continue;
            }
            match fs::remove_file(&path) {
                Ok(()) => removed += 1,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => {
                    log::error!(
                        target: "voicedeck::history",
                        "Could not delete recording file {}: {err}",
                        path.display()
                    );
                    return Err(AppError::storage(format!(
                        "the recording file could not be deleted: {err}"
                    )));
                }
            }
        }
    }
    log::info!(
        target: "voicedeck::history",
        "Cleared dictation history and removed {removed} remaining recording file(s)"
    );
    Ok(removed)
}

/// Ensures `recordings_dir` exists and delegates opening it in the OS file manager to `open`.
pub(crate) fn open_recordings_folder_with(
    recordings_dir: &Path,
    open: impl FnOnce(&Path) -> Result<(), String>,
) -> AppResult<()> {
    fs::create_dir_all(recordings_dir).map_err(|err| {
        log::error!(
            target: "voicedeck::history",
            "Could not create recordings directory {}: {err}",
            recordings_dir.display()
        );
        AppError::storage(format!("the folder for recordings cannot be made: {err}"))
    })?;
    open(recordings_dir).map_err(|err| {
        log::error!(
            target: "voicedeck::history",
            "Could not open recordings directory {}: {err}",
            recordings_dir.display()
        );
        AppError::storage(format!("the recordings folder could not be opened: {err}"))
    })
}

#[tauri::command]
pub(crate) async fn clear_history(app: AppHandle) -> Result<(), Problem> {
    let history = history(&app)?;
    let dir = recordings_dir(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        clear_history_and_recordings(&*history, &dir)
            .map(|_| ())
            .map_err(problem)
    })
    .await
    .map_err(internal)?
}

/// Opens the local recordings directory in the platform's native file manager, creating it first
/// if no recordings have been written yet.
#[tauri::command]
pub(crate) fn open_recordings_folder(app: AppHandle) -> Result<(), Problem> {
    let dir = recordings_dir(&app)?;
    open_recordings_folder_with(&dir, |path| {
        let path_text = path
            .to_str()
            .ok_or_else(|| "the recordings folder path is not valid UTF-8".to_owned())?;
        app.opener()
            .open_path(path_text, None::<&str>)
            .map_err(|err| err.to_string())
    })
    .map_err(problem)
}

/// Reads the saved recording bytes for one history entry after verifying the path stays inside
/// the app's recordings directory.
#[tauri::command]
pub(crate) async fn read_history_audio(
    app: AppHandle,
    id: String,
) -> Result<tauri::ipc::Response, Problem> {
    let history = history(&app)?;
    let dir = recordings_dir(&app)?;
    let bytes = tauri::async_runtime::spawn_blocking(move || {
        read_entry_audio_bytes(&dir, &*history, &HistoryId::new(id)).map_err(problem)
    })
    .await
    .map_err(internal)??;
    Ok(tauri::ipc::Response::new(bytes))
}

#[cfg(test)]
#[path = "history_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "history_settings_tests.rs"]
mod settings_tests;
