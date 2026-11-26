//! The commands that list, download, pause, discard, delete and import speech and language models.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};

use dictation_types::{ModelInstallState, ModelKind, ModelStatus};

use super::file_dialog::pick_folder;
use super::*;

#[derive(Default)]
pub(super) struct ActiveInstalls {
    entries: Mutex<HashMap<String, Arc<ActiveInstall>>>,
}

struct ActiveInstall {
    cancel: CancelToken,
    discard_on_cancel: AtomicBool,
    discarded: AtomicBool,
    finished: (Mutex<bool>, Condvar),
}

struct ActiveInstallGuard<'a> {
    registry: &'a ActiveInstalls,
    model: String,
    entry: Arc<ActiveInstall>,
}

impl ActiveInstall {
    fn new() -> Self {
        Self {
            cancel: CancelToken::new(),
            discard_on_cancel: AtomicBool::new(false),
            discarded: AtomicBool::new(false),
            finished: (Mutex::new(false), Condvar::new()),
        }
    }

    fn mark_finished(&self) {
        let (lock, condvar) = &self.finished;
        let mut done = lock.lock().unwrap_or_else(PoisonError::into_inner);
        *done = true;
        condvar.notify_all();
    }

    fn wait_finished(&self) {
        let (lock, condvar) = &self.finished;
        let mut done = lock.lock().unwrap_or_else(PoisonError::into_inner);
        while !*done {
            done = condvar.wait(done).unwrap_or_else(PoisonError::into_inner);
        }
    }
}

impl Drop for ActiveInstallGuard<'_> {
    fn drop(&mut self) {
        self.registry
            .entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.model);
        self.entry.mark_finished();
    }
}

impl ActiveInstalls {
    fn begin(&self, model: &str) -> AppResult<ActiveInstallGuard<'_>> {
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        if entries.contains_key(model) {
            return Err(AppError::already_exists(format!(
                "model {model} is already being installed"
            )));
        }
        let entry = Arc::new(ActiveInstall::new());
        entries.insert(model.to_owned(), Arc::clone(&entry));
        Ok(ActiveInstallGuard {
            registry: self,
            model: model.to_owned(),
            entry,
        })
    }

    pub(super) fn cancel(&self, model: &str) {
        if let Some(entry) = self
            .entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(model)
        {
            entry.cancel.cancel();
        }
    }

    fn request_discard(&self, model: &str) -> Option<Arc<ActiveInstall>> {
        let entry = self
            .entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(model)
            .cloned();
        if let Some(entry) = &entry {
            entry.discard_on_cancel.store(true, Ordering::Release);
            entry.cancel.cancel();
        }
        entry
    }
}

pub(super) fn run_model_install(
    models: &dyn ModelStore,
    installs: &ActiveInstalls,
    model: &str,
    progress: &dyn Fn(&DownloadProgress),
) -> AppResult<ModelStatus> {
    let guard = installs.begin(model)?;
    let id = ModelId::new(model);
    match models.install(&id, progress, &guard.entry.cancel) {
        Err(error) if error.kind == ErrorKind::Cancelled => {
            if guard.entry.discard_on_cancel.load(Ordering::Acquire) {
                match models.discard_partial(&id) {
                    Ok(removed) => {
                        if removed {
                            guard.entry.discarded.store(true, Ordering::Release);
                        }
                    }
                    Err(discard_err) => {
                        log::error!(
                            target: "voicedeck::desktop::models",
                            "failed to discard cancelled download model={} kind={:?} error={}",
                            id,
                            discard_err.kind,
                            discard_err.message
                        );
                        return Err(discard_err);
                    }
                }
            }
            models
                .get_status(&id)?
                .ok_or_else(|| AppError::not_found(format!("model {id} is not in the catalog")))
        }
        Err(error) => {
            log::error!(
                target: "voicedeck::desktop::models",
                "model install failed model={} kind={:?} error={}",
                id,
                error.kind,
                error.message
            );
            Err(error)
        }
        Ok(status) => Ok(status),
    }
}

pub(super) fn discard_model_partial(
    models: &dyn ModelStore,
    installs: &ActiveInstalls,
    model: &str,
) -> AppResult<bool> {
    let id = ModelId::new(model);
    let already_discarded = if let Some(active) = installs.request_discard(model) {
        active.wait_finished();
        active.discarded.load(Ordering::Acquire)
    } else {
        false
    };
    let removed_now = match models.discard_partial(&id) {
        Ok(removed) => removed,
        Err(error) => {
            log::error!(
                target: "voicedeck::desktop::models",
                "discard_partial failed model={} kind={:?} error={}",
                id,
                error.kind,
                error.message
            );
            return Err(error);
        }
    };
    Ok(already_discarded || removed_now)
}

fn speech_model_views(statuses: &[ModelStatus]) -> Vec<ModelView> {
    statuses
        .iter()
        .filter(|status| status.descriptor.kind == ModelKind::Asr)
        .map(ModelView::from)
        .collect()
}

pub(super) fn saved_uses_model(saved: &SavedDictation, model: &str) -> bool {
    let target = model.trim();
    if target.is_empty() {
        return false;
    }
    saved.local_model.as_deref().map(str::trim) == Some(target)
        || saved.fallbacks.iter().any(|entry| match entry {
            saved::SavedFallback::Local { model_id } => model_id.trim() == target,
            saved::SavedFallback::System | saved::SavedFallback::Cloud { .. } => false,
        })
        || saved.llm_model.as_deref().map(str::trim) == Some(target)
        || saved.translation_llm_model.as_deref().map(str::trim) == Some(target)
        || saved.ask_llm_model.as_deref().map(str::trim) == Some(target)
}

pub(super) fn reapply_if_model_used_with<F>(
    saved: Option<&SavedDictation>,
    model: &str,
    apply: F,
) -> bool
where
    F: FnOnce(&SavedDictation) -> AppResult<()>,
{
    let Some(saved) = saved else {
        return false;
    };
    if !saved_uses_model(saved, model) {
        return false;
    }
    match apply(saved) {
        Ok(()) => true,
        Err(error) => {
            log::warn!(
                "Saved dictation settings could not be reapplied for model '{model}' (kind={}): {error}",
                error.kind.code()
            );
            false
        }
    }
}

/// Clears any recorded preload failure for `model` and reapplies saved dictation settings when
/// `model` is selected as a speech or language model. Failures are logged rather than surfaced as
/// a model installation error after files are already installed.
pub(super) fn reapply_if_model_used(app: &AppHandle, model: &str) {
    let Ok(dictation) = state(app) else {
        return;
    };
    let trimmed = model.trim();
    if !trimmed.is_empty() {
        dictation
            .runtime
            .clear_preload_failure(&ModelId::new(trimmed));
    }
    let saved = load_for_dictation(app, &dictation);
    reapply_if_model_used_with(saved.as_ref(), model, |saved| dictation.apply(saved));
}

pub(crate) fn ensure_importable_model(models: &dyn ModelStore, id: &ModelId) -> AppResult<()> {
    let status = models
        .get_status(id)?
        .ok_or_else(|| AppError::not_found(format!("model {id} is not in the catalog")))?;
    let descriptor = &status.descriptor;
    if descriptor.provided_by_system || descriptor.runs_in_cloud || descriptor.files.is_empty() {
        return Err(AppError::unsupported(format!(
            "model {id} cannot be imported from local files"
        )));
    }
    Ok(())
}

pub(crate) fn import_model_from_folder(
    models: &dyn ModelStore,
    id: &ModelId,
    folder: &Path,
) -> AppResult<ModelView> {
    ensure_importable_model(models, id)?;
    let status = models.import_local(id, folder)?;
    Ok(ModelView::from(&status))
}

/// The folder the speech models are downloaded into, to show the user.
#[tauri::command]
pub(crate) fn models_location(app: AppHandle) -> Result<String, Problem> {
    Ok(models_folder(&app).map_err(problem)?.display().to_string())
}

#[tauri::command]
pub(crate) fn list_models(app: AppHandle) -> Result<Vec<ModelView>, Problem> {
    let statuses = state(&app)?.models.list_statuses().map_err(problem)?;
    Ok(speech_model_views(&statuses))
}

/// Downloads a model, telling the page how far it got on `model-progress`; paused by
/// [`cancel_model_install`] or aborted and cleared by [`discard_model_download`], after which the
/// model is reported as it was left.
#[tauri::command]
pub(crate) async fn install_model(app: AppHandle, model: String) -> Result<ModelView, Problem> {
    let worker = app.clone();
    let id = model.clone();
    let every = Duration::from_millis(crate::app_config().download_progress_interval_ms);
    let status = tauri::async_runtime::spawn_blocking(move || {
        let dictation = state(&worker)?;
        let last = Mutex::new(None::<Instant>);
        let progress = |progress: &DownloadProgress| {
            let mut last = last.lock().unwrap_or_else(PoisonError::into_inner);
            let finished = progress.downloaded_bytes == progress.total_bytes;
            if finished || last.is_none_or(|at| at.elapsed() >= every) {
                *last = Some(Instant::now());
                let _ = worker.emit("model-progress", ProgressView::from(progress));
            }
        };
        run_model_install(&*dictation.models, &dictation.installs, &id, &progress).map_err(problem)
    })
    .await
    .map_err(internal)??;
    if matches!(status.state, ModelInstallState::Installed { .. }) {
        reapply_if_model_used(&app, &model);
    }
    Ok(ModelView::from(&status))
}

/// Pauses an active download by cancelling it while keeping its partial files on disk.
#[tauri::command]
pub(crate) fn cancel_model_install(app: AppHandle, model: String) -> Result<(), Problem> {
    state(&app)?.installs.cancel(&model);
    Ok(())
}

/// Cancels any active download for `model` and deletes its partial download files without touching
/// any already installed model copy.
#[tauri::command]
pub(crate) async fn discard_model_download(app: AppHandle, model: String) -> Result<bool, Problem> {
    let worker = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let dictation = state(&worker)?;
        discard_model_partial(&*dictation.models, &dictation.installs, &model).map_err(problem)
    })
    .await
    .map_err(internal)?
}

#[tauri::command]
pub(crate) async fn delete_model(app: AppHandle, model: String) -> Result<bool, Problem> {
    let worker = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let dictation = state(&worker)?;
        let id = ModelId::new(&model);
        if dictation
            .catalog
            .get(&id)
            .is_some_and(|entry| entry.kind == ModelKind::Llm)
        {
            dictation.runtime.unload_llm(&id);
        }
        dictation.models.delete(&id).map_err(problem)
    })
    .await
    .map_err(internal)?
}

/// Prompts with a native folder chooser and imports local model files from the chosen folder.
/// Returns `None` when the user cancels the dialog.
#[tauri::command]
pub(crate) async fn import_model(
    app: AppHandle,
    window: tauri::WebviewWindow,
    model: String,
    title: String,
) -> Result<Option<ModelView>, Problem> {
    let model_id = ModelId::new(&model);
    ensure_importable_model(&*state(&app)?.models, &model_id).map_err(problem)?;
    let Some(folder) = pick_folder(&app, &window, &title).await? else {
        return Ok(None);
    };
    let worker = app.clone();
    let id = model_id.clone();
    let view = tauri::async_runtime::spawn_blocking(move || {
        import_model_from_folder(&*state(&worker)?.models, &id, &folder).map_err(problem)
    })
    .await
    .map_err(internal)??;
    reapply_if_model_used(&app, &model);
    Ok(Some(view))
}

#[cfg(test)]
#[path = "models_tests.rs"]
mod tests;
