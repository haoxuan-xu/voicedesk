//! Tauri commands for inspecting, downloading, cancelling, and releasing macOS system speech
//! recognition language assets.

use std::collections::HashMap;
use std::sync::PoisonError;
use std::time::Duration;

use asr_local::SystemSpeechAssetTuning;
use dictation_types::{AppError, CancelToken, ErrorKind, Language, ModelDescriptor, ModelId};
use engine_worker::{
    SystemSpeechAssetProgress, SystemSpeechAssetState, SystemSpeechAssetStatus, WorkerCommand,
    install_system_speech_asset as worker_install_asset,
    query_system_speech_assets as worker_query_assets,
    release_system_speech_asset as worker_release_asset,
};
use serde::Serialize;
use tauri::{AppHandle, Emitter};

use super::models::reapply_if_model_used;
use super::problem::{Problem, internal, problem};
use super::state;
use super::system_speech_progress::run_with_progress_throttle;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SystemSpeechAssetItemView {
    /// Original language tag from user settings (e.g. `zh-CN`, `en-US`).
    language: String,
    /// Mapped system locale identifier (e.g. `zh_CN`), or `null` when unsupported.
    locale: Option<String>,
    /// `installed`, `downloadable`, `downloading` or `unsupported`.
    state: &'static str,
    /// Whether this locale currently occupies a system reservation slot.
    reserved: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SystemSpeechAssetsView {
    available: bool,
    max_reserved_locales: usize,
    reserved_locales: Vec<String>,
    items: Vec<SystemSpeechAssetItemView>,
}

impl SystemSpeechAssetsView {
    fn unavailable(languages: &[String]) -> Self {
        Self {
            available: false,
            max_reserved_locales: 0,
            reserved_locales: Vec::new(),
            items: languages
                .iter()
                .map(|language| SystemSpeechAssetItemView {
                    language: language.clone(),
                    locale: None,
                    state: "unsupported",
                    reserved: false,
                })
                .collect(),
        }
    }
}

/// Emitted on `system-speech-asset-progress`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SystemSpeechAssetProgressView {
    model: String,
    locale: String,
    completed_units: u64,
    total_units: u64,
    percent: Option<u8>,
    indeterminate: bool,
}

impl SystemSpeechAssetProgressView {
    fn from_progress(model: &str, progress: &SystemSpeechAssetProgress) -> Self {
        Self {
            model: model.to_owned(),
            locale: progress.locale.clone(),
            completed_units: progress.completed_units,
            total_units: progress.total_units,
            percent: progress.percent,
            indeterminate: progress.indeterminate,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SystemSpeechAssetInstallOutcomeView {
    /// `installed` or `cancelled`.
    status: &'static str,
    locale: String,
    resolved_locale: Option<String>,
    reserved_locales: Vec<String>,
    max_reserved_locales: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SystemSpeechAssetReleaseView {
    locale: String,
    released: bool,
    reserved_locales: Vec<String>,
    max_reserved_locales: usize,
}

fn state_name(state: SystemSpeechAssetState) -> &'static str {
    match state {
        SystemSpeechAssetState::Installed => "installed",
        SystemSpeechAssetState::Downloadable => "downloadable",
        SystemSpeechAssetState::Downloading => "downloading",
        SystemSpeechAssetState::Unsupported => "unsupported",
    }
}

/// Resolves each user language tag against the model's `locale.*` settings and returns the
/// deduplicated list of system locales to query.
pub(super) fn plan_locale_queries(
    model: &ModelDescriptor,
    languages: &[String],
) -> (Vec<(String, Option<String>)>, Vec<String>) {
    let mut mapped = Vec::with_capacity(languages.len());
    let mut unique_locales = Vec::new();
    for raw in languages {
        let locale = Language::parse(raw)
            .ok()
            .and_then(|tag| asr_local::resolve_locale_for_language(model, &tag));
        if let Some(ref id) = locale
            && !unique_locales.contains(id)
        {
            unique_locales.push(id.clone());
        }
        mapped.push((raw.clone(), locale));
    }
    (mapped, unique_locales)
}

fn assemble_assets_view(
    mapped: &[(String, Option<String>)],
    status: &SystemSpeechAssetStatus,
) -> SystemSpeechAssetsView {
    let by_locale: HashMap<&str, _> = status
        .locales
        .iter()
        .map(|entry| (entry.locale.as_str(), entry))
        .collect();
    let items = mapped
        .iter()
        .map(|(language, mapped_locale)| match mapped_locale {
            Some(locale) => match by_locale.get(locale.as_str()) {
                Some(entry) => SystemSpeechAssetItemView {
                    language: language.clone(),
                    locale: entry
                        .resolved_locale
                        .clone()
                        .or_else(|| Some(locale.clone())),
                    state: state_name(entry.state),
                    reserved: entry.reserved,
                },
                None => SystemSpeechAssetItemView {
                    language: language.clone(),
                    locale: Some(locale.clone()),
                    state: "unsupported",
                    reserved: false,
                },
            },
            None => SystemSpeechAssetItemView {
                language: language.clone(),
                locale: None,
                state: "unsupported",
                reserved: false,
            },
        })
        .collect();
    SystemSpeechAssetsView {
        available: status.available,
        max_reserved_locales: status.max_reserved_locales,
        reserved_locales: status.reserved_locales.clone(),
        items,
    }
}

fn lookup_system_model_and_worker(
    app: &AppHandle,
    model_id: &str,
) -> Result<
    (
        ModelDescriptor,
        Option<WorkerCommand>,
        u64,
        SystemSpeechAssetTuning,
        bool,
    ),
    Problem,
> {
    let dictation = state(app)?;
    let id = ModelId::new(model_id);
    let descriptor = dictation.catalog.get(&id).cloned().ok_or_else(|| {
        problem(AppError::not_found(format!(
            "model {id} is not in the catalog"
        )))
    })?;
    if !descriptor.provided_by_system {
        return Err(problem(AppError::validation(format!(
            "model {id} is not provided by the system"
        ))));
    }
    let worker = dictation.workers.get(&descriptor.engine).cloned();
    Ok((
        descriptor,
        worker,
        dictation.worker_parent_check_ms,
        dictation.system_speech_assets_tuning.clone(),
        dictation.system_speech_assets,
    ))
}

fn map_query_result(
    mapped: &[(String, Option<String>)],
    languages: &[String],
    result: Result<SystemSpeechAssetStatus, AppError>,
) -> Result<SystemSpeechAssetsView, Problem> {
    match result {
        Ok(status) => Ok(assemble_assets_view(mapped, &status)),
        Err(error)
            if matches!(
                error.kind,
                ErrorKind::Unsupported | ErrorKind::SystemSpeechUnsupportedOsVersion
            ) =>
        {
            log::warn!(
                "System speech assets unavailable (kind={}): {error}",
                error.kind.code()
            );
            Ok(SystemSpeechAssetsView::unavailable(languages))
        }
        Err(error) => Err(problem(error)),
    }
}

#[tauri::command]
pub(crate) async fn query_system_speech_assets(
    app: AppHandle,
    model: String,
    languages: Vec<String>,
) -> Result<SystemSpeechAssetsView, Problem> {
    let (descriptor, worker, parent_check_ms, asset_tuning, supported) =
        lookup_system_model_and_worker(&app, &model)?;
    if !supported {
        return Ok(SystemSpeechAssetsView::unavailable(&languages));
    }
    let Some(worker_cmd) = worker else {
        log::warn!(
            "System speech helper binary is missing for engine '{}'",
            descriptor.engine
        );
        return Ok(SystemSpeechAssetsView::unavailable(&languages));
    };
    let (mapped, query_locales) = plan_locale_queries(&descriptor, &languages);
    let result = tauri::async_runtime::spawn_blocking(move || {
        worker_query_assets(&worker_cmd, &query_locales, parent_check_ms, &asset_tuning)
    })
    .await
    .map_err(internal)?;
    map_query_result(&mapped, &languages, result)
}

#[tauri::command]
pub(crate) async fn install_system_speech_asset(
    app: AppHandle,
    model: String,
    locale: String,
) -> Result<SystemSpeechAssetInstallOutcomeView, Problem> {
    let trimmed = locale.trim().to_owned();
    if trimmed.is_empty() {
        return Err(problem(AppError::validation(
            "system speech locale must not be empty",
        )));
    }
    let (descriptor, worker, parent_check_ms, asset_tuning, supported) =
        lookup_system_model_and_worker(&app, &model)?;
    if !supported {
        return Err(problem(AppError::unsupported(
            "system speech asset management is not supported on this platform",
        )));
    }
    let worker_cmd = worker.ok_or_else(|| {
        problem(AppError::unsupported(format!(
            "system speech helper binary is missing for engine '{}'",
            descriptor.engine
        )))
    })?;

    let cancel = CancelToken::new();
    {
        let dictation = state(&app)?;
        let mut installs = dictation
            .system_asset_installs
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if installs.contains_key(&trimmed) {
            return Err(problem(AppError::already_exists(format!(
                "system speech asset '{trimmed}' is already downloading"
            ))));
        }
        installs.insert(trimmed.clone(), cancel.clone());
    }

    let emitter = app.clone();
    let model_name = model.clone();
    let locale_arg = trimmed.clone();
    let every = Duration::from_millis(crate::app_config().download_progress_interval_ms);
    let task_result = tauri::async_runtime::spawn_blocking(move || {
        run_with_progress_throttle(
            every,
            |progress| {
                let _ = emitter.emit(
                    "system-speech-asset-progress",
                    SystemSpeechAssetProgressView::from_progress(&model_name, progress),
                );
            },
            |on_progress| {
                worker_install_asset(
                    &worker_cmd,
                    &locale_arg,
                    parent_check_ms,
                    &asset_tuning,
                    on_progress,
                    &cancel,
                )
            },
        )
    })
    .await;

    state(&app)?
        .system_asset_installs
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&trimmed);

    let outcome = task_result.map_err(internal)?;
    match outcome {
        Ok(installed) => {
            reapply_if_model_used(&app, &model);
            Ok(SystemSpeechAssetInstallOutcomeView {
                status: "installed",
                locale: installed.locale,
                resolved_locale: Some(installed.resolved_locale),
                reserved_locales: installed.reserved_locales,
                max_reserved_locales: installed.max_reserved_locales,
            })
        }
        Err(error) if error.kind == ErrorKind::Cancelled => {
            Ok(SystemSpeechAssetInstallOutcomeView {
                status: "cancelled",
                locale: trimmed,
                resolved_locale: None,
                reserved_locales: Vec::new(),
                max_reserved_locales: 0,
            })
        }
        Err(error) => Err(problem(error)),
    }
}

#[tauri::command]
pub(crate) fn cancel_system_speech_asset_install(
    app: AppHandle,
    locale: String,
) -> Result<(), Problem> {
    let trimmed = locale.trim();
    if let Some(cancel) = state(&app)?
        .system_asset_installs
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(trimmed)
    {
        cancel.cancel();
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn release_system_speech_asset(
    app: AppHandle,
    model: String,
    locale: String,
) -> Result<SystemSpeechAssetReleaseView, Problem> {
    let trimmed = locale.trim().to_owned();
    if trimmed.is_empty() {
        return Err(problem(AppError::validation(
            "system speech locale to release must not be empty",
        )));
    }
    let (descriptor, worker, parent_check_ms, asset_tuning, supported) =
        lookup_system_model_and_worker(&app, &model)?;
    if !supported {
        return Err(problem(AppError::unsupported(
            "system speech asset management is not supported on this platform",
        )));
    }
    let worker_cmd = worker.ok_or_else(|| {
        problem(AppError::unsupported(format!(
            "system speech helper binary is missing for engine '{}'",
            descriptor.engine
        )))
    })?;
    let released = tauri::async_runtime::spawn_blocking(move || {
        worker_release_asset(&worker_cmd, &trimmed, parent_check_ms, &asset_tuning)
    })
    .await
    .map_err(internal)?
    .map_err(problem)?;
    Ok(SystemSpeechAssetReleaseView {
        locale: released.locale,
        released: released.released,
        reserved_locales: released.reserved_locales,
        max_reserved_locales: released.max_reserved_locales,
    })
}

#[cfg(test)]
#[path = "system_speech_assets_tests.rs"]
mod tests;
