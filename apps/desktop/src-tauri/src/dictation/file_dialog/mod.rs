//! Native file and folder dialogs opened from the Rust backend so the frontend never supplies
//! arbitrary filesystem paths.

#[cfg(target_os = "macos")]
mod macos;
#[cfg(test)]
mod tests;

use std::ffi::OsString;
use std::fs;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::mpsc;

use tauri::AppHandle;
use tauri_plugin_dialog::{DialogExt, FilePath};

use super::problem::{Problem, internal, storage};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SaveDialogPrompt {
    pub(crate) directory: Option<PathBuf>,
    pub(crate) file_name: String,
}

/// Trims whitespace and any leading dots from a file extension.
pub(crate) fn normalize_extension(extension: &str) -> Option<&str> {
    let trimmed = extension.trim().trim_start_matches('.');
    (!trimmed.is_empty()).then_some(trimmed)
}

/// Ensures `name` ends with `.{extension}` (case-insensitive), trimming trailing bare dots before
/// appending so dots inside the stem (such as version numbers) stay intact.
pub(crate) fn ensure_file_name_extension(name: &str, extension: &str) -> String {
    let base = name.trim();
    let Some(ext) = normalize_extension(extension) else {
        return base.to_owned();
    };
    let suffix = format!(".{ext}");
    if base
        .to_ascii_lowercase()
        .ends_with(&suffix.to_ascii_lowercase())
    {
        base.to_owned()
    } else {
        let stripped = base.trim_end_matches('.');
        format!("{stripped}{suffix}")
    }
}

/// Ensures `path` ends with `.{extension}` (case-insensitive) by appending rather than replacing
/// any unrelated dot segment in the file stem.
pub(crate) fn ensure_file_extension(path: PathBuf, extension: &str) -> PathBuf {
    let Some(ext) = normalize_extension(extension) else {
        return path;
    };
    let already_matches = path
        .extension()
        .and_then(|value| value.to_str())
        .is_some_and(|current| current.eq_ignore_ascii_case(ext));
    if already_matches {
        return path;
    }
    let Some(file_name) = path.file_name() else {
        return path;
    };
    let mut updated = OsString::new();
    if let Some(name_str) = file_name.to_str() {
        updated.push(name_str.trim_end_matches('.'));
    } else {
        updated.push(file_name);
    }
    updated.push(".");
    updated.push(ext);
    path.with_file_name(updated)
}

/// Formats a save-dialog filter label with ` (*.ext)` so native type selectors show the exact
/// extension alongside the localized format name.
#[cfg(any(not(target_os = "macos"), test))]
pub(crate) fn format_filter_label(filter_name: &str, extension: Option<&str>) -> String {
    let label = filter_name.trim();
    let Some(ext) = extension.and_then(normalize_extension) else {
        return label.to_owned();
    };
    let marker = format!(".{}", ext.to_ascii_lowercase());
    if label.to_ascii_lowercase().contains(&marker) {
        label.to_owned()
    } else if label.is_empty() {
        format!("*.{ext}")
    } else {
        format!("{label} (*.{ext})")
    }
}

/// Builds the save-panel header message shown above the name field on macOS, where the panel has
/// no titlebar and does not display a custom filter name dropdown.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn format_macos_save_message(
    title: &str,
    filter_name: &str,
    extension: Option<&str>,
) -> String {
    let title = title.trim();
    let filter = filter_name.trim();
    let format_part = match (filter.is_empty(), extension.and_then(normalize_extension)) {
        (false, Some(ext)) => {
            let marker = format!(".{}", ext.to_ascii_lowercase());
            if filter.to_ascii_lowercase().contains(&marker) {
                filter.to_owned()
            } else {
                format!("{filter} (.{ext})")
            }
        }
        (false, None) => filter.to_owned(),
        (true, Some(ext)) => format!(".{ext}"),
        (true, None) => String::new(),
    };
    match (title.is_empty(), format_part.is_empty()) {
        (false, false) => format!("{title} — {format_part}"),
        (false, true) => title.to_owned(),
        (true, false) => format_part,
        (true, true) => String::new(),
    }
}

/// Drives the save dialog and enforces the required extension without silently overwriting an
/// existing file. When restoring a removed extension collides with an already-existing path, the
/// dialog re-opens in that directory with the extended name so the OS overwrite confirmation runs.
pub(crate) async fn pick_save_path_with<F, Fut>(
    default_name: &str,
    extension: Option<&str>,
    mut show_dialog: F,
) -> Result<Option<PathBuf>, Problem>
where
    F: FnMut(SaveDialogPrompt) -> Fut,
    Fut: Future<Output = Result<Option<PathBuf>, Problem>>,
{
    let ext = extension.and_then(normalize_extension);
    let mut prompt = SaveDialogPrompt {
        directory: None,
        file_name: match ext {
            Some(ext) => ensure_file_name_extension(default_name, ext),
            None => default_name.trim().to_owned(),
        },
    };

    loop {
        let Some(picked) = show_dialog(prompt.clone()).await? else {
            return Ok(None);
        };
        let Some(ext) = ext else {
            return Ok(Some(picked));
        };
        let normalized = ensure_file_extension(picked.clone(), ext);
        if normalized != picked && fs::symlink_metadata(&normalized).is_ok() {
            prompt = SaveDialogPrompt {
                directory: normalized.parent().map(Path::to_path_buf),
                file_name: normalized
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| prompt.file_name.clone()),
            };
            continue;
        }
        return Ok(Some(normalized));
    }
}

async fn receive_path(rx: mpsc::Receiver<Option<FilePath>>) -> Result<Option<PathBuf>, Problem> {
    let picked = tauri::async_runtime::spawn_blocking(move || rx.recv())
        .await
        .map_err(internal)?
        .map_err(internal)?;
    picked
        .map(|path| path.into_path().map_err(storage))
        .transpose()
}

pub(crate) async fn pick_save_path(
    app: &AppHandle,
    window: &tauri::WebviewWindow,
    title: &str,
    default_name: &str,
    filter_name: &str,
    extension: Option<&str>,
) -> Result<Option<PathBuf>, Problem> {
    let ext = extension.and_then(normalize_extension);
    pick_save_path_with(default_name, ext, |prompt| async move {
        #[cfg(target_os = "macos")]
        {
            macos::pick_save_path(
                app,
                window,
                title,
                prompt.directory.as_deref(),
                &prompt.file_name,
                filter_name,
                ext,
            )
            .await
        }

        #[cfg(not(target_os = "macos"))]
        {
            let (tx, rx) = mpsc::sync_channel(1);
            let mut dialog = app
                .dialog()
                .file()
                .set_parent(window)
                .set_title(title)
                .set_file_name(&prompt.file_name);
            if let Some(dir) = prompt.directory.as_deref() {
                dialog = dialog.set_directory(dir);
            }
            if let Some(ext) = ext {
                let label = format_filter_label(filter_name, Some(ext));
                dialog = dialog.add_filter(&label, &[ext]);
            }
            dialog.save_file(move |picked| {
                let _ = tx.send(picked);
            });
            receive_path(rx).await
        }
    })
    .await
}

pub(crate) async fn pick_open_file(
    app: &AppHandle,
    window: &tauri::WebviewWindow,
    title: &str,
    filter_name: &str,
    extensions: &[&str],
) -> Result<Option<PathBuf>, Problem> {
    let (tx, rx) = mpsc::sync_channel(1);
    let mut dialog = app.dialog().file().set_parent(window).set_title(title);
    if !extensions.is_empty() {
        dialog = dialog.add_filter(filter_name, extensions);
    }
    dialog.pick_file(move |picked| {
        let _ = tx.send(picked);
    });
    receive_path(rx).await
}

pub(crate) async fn pick_folder(
    app: &AppHandle,
    window: &tauri::WebviewWindow,
    title: &str,
) -> Result<Option<PathBuf>, Problem> {
    let (tx, rx) = mpsc::sync_channel(1);
    app.dialog()
        .file()
        .set_parent(window)
        .set_title(title)
        .pick_folder(move |picked| {
            let _ = tx.send(picked);
        });
    receive_path(rx).await
}
