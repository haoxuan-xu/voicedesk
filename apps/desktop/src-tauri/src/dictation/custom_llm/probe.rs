//! Connectivity probe state, credential lookup, and Tauri commands for custom language models.

use std::sync::{Arc, Mutex, PoisonError};

use dictation_api::SecretStore;
use dictation_types::{AppError, AppResult, CancelToken, SecretString};
use llm_cloud::{
    ConnectionTestFailure, ConnectionTestOutcome, ConnectionTestRequest, test_connection,
};
use serde::{Deserialize, Serialize};
use tauri::AppHandle;

use super::{SavedCustomLlm, resolve_preset_params};
use crate::LlmPresetConfig;
use crate::dictation::problem::{Problem, internal, problem};
use crate::dictation::state;

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TestLlmConnectionInput {
    pub endpoint: String,
    pub remote_model: String,
    #[serde(default)]
    pub preset_id: Option<String>,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub clear_api_key: bool,
    #[serde(default)]
    pub existing_model_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LlmConnectionTestView {
    pub ok: bool,
    pub normalized_endpoint: Option<String>,
    pub latency_ms: Option<u64>,
    pub failure_reason: Option<&'static str>,
    /// Concise error message reported by the remote service when `failure_reason` is `serviceError`.
    pub service_message: Option<String>,
}

pub(crate) fn connection_failure_reason(kind: ConnectionTestFailure) -> &'static str {
    match kind {
        ConnectionTestFailure::InvalidEndpoint => "invalidEndpoint",
        ConnectionTestFailure::Unreachable => "unreachable",
        ConnectionTestFailure::Timeout => "timeout",
        ConnectionTestFailure::AuthenticationFailed => "authenticationFailed",
        ConnectionTestFailure::ModelNotFound => "modelNotFound",
        ConnectionTestFailure::RateLimited => "rateLimited",
        ConnectionTestFailure::ServiceError => "serviceError",
        ConnectionTestFailure::Cancelled => "cancelled",
    }
}

impl LlmConnectionTestView {
    pub(crate) fn from_outcome(outcome: ConnectionTestOutcome) -> Self {
        match outcome {
            ConnectionTestOutcome::Ok {
                endpoint,
                latency_ms,
            } => Self {
                ok: true,
                normalized_endpoint: Some(endpoint),
                latency_ms: Some(latency_ms),
                failure_reason: None,
                service_message: None,
            },
            ConnectionTestOutcome::Err {
                kind,
                detail,
                server_message,
            } => {
                log::error!("Custom LLM connection test failed ({kind:?}): {detail}");
                Self {
                    ok: false,
                    normalized_endpoint: None,
                    latency_ms: None,
                    failure_reason: Some(connection_failure_reason(kind)),
                    service_message: (kind == ConnectionTestFailure::ServiceError)
                        .then_some(server_message)
                        .flatten(),
                }
            }
        }
    }
}

/// Tracks the currently running connectivity probe so starting another probe or closing the
/// editor cancels any in-flight HTTP request immediately.
#[derive(Default)]
pub(crate) struct ProbeSlot {
    active: Mutex<Option<CancelToken>>,
}

impl ProbeSlot {
    pub(crate) fn start(self: &Arc<Self>) -> ProbeGuard {
        let token = CancelToken::new();
        let previous = self
            .active
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .replace(token.clone());
        if let Some(old) = previous {
            old.cancel();
        }
        ProbeGuard {
            slot: Arc::clone(self),
            token,
        }
    }

    pub(crate) fn cancel(&self) {
        if let Some(active) = self
            .active
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            active.cancel();
        }
    }
}

pub(crate) struct ProbeGuard {
    slot: Arc<ProbeSlot>,
    token: CancelToken,
}

impl ProbeGuard {
    pub(crate) fn token(&self) -> &CancelToken {
        &self.token
    }
}

impl Drop for ProbeGuard {
    fn drop(&mut self) {
        let mut active = self
            .slot
            .active
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if active
            .as_ref()
            .is_some_and(|current| current.is_same(&self.token))
        {
            *active = None;
        }
    }
}

/// Resolves the credential to send during a connectivity probe, reading an existing model's
/// stored secret directly from `SecretStore` when the user leaves the password field blank.
pub(crate) fn resolve_probe_credential(
    input: &TestLlmConnectionInput,
    custom_entries: &[SavedCustomLlm],
    secrets: &dyn SecretStore,
) -> AppResult<Option<SecretString>> {
    let entered = input
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    if input.clear_api_key && entered.is_some() {
        return Err(AppError::validation(
            "cannot supply a new API key and clear the API key at the same time",
        ));
    }
    if let Some(raw) = entered {
        return Ok(Some(SecretString::try_new(raw)?));
    }
    if input.clear_api_key {
        return Ok(None);
    }
    let Some(existing_id) = input
        .existing_model_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return Ok(None);
    };
    let Some(entry) = custom_entries.iter().find(|entry| entry.id == existing_id) else {
        return Ok(None);
    };
    let Some(secret_key) = entry.secret_key.as_deref() else {
        return Ok(None);
    };
    Ok(secrets
        .get_secret(secret_key)?
        .filter(|secret| !secret.is_empty()))
}

/// Resolves the `reasoning_effort` field that normal requests will send for this entry or preset,
/// using the same preset-matching rule as runtime descriptors.
pub(crate) fn resolve_probe_reasoning_effort(
    input: &TestLlmConnectionInput,
    custom_entries: &[SavedCustomLlm],
    presets: &[LlmPresetConfig],
) -> Option<String> {
    let preset_id = input
        .preset_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .or_else(|| {
            input
                .existing_model_id
                .as_deref()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .and_then(|existing_id| {
                    custom_entries
                        .iter()
                        .find(|entry| entry.id == existing_id)
                        .and_then(|entry| entry.preset_id.as_deref())
                })
        });
    resolve_preset_params(presets, preset_id, &input.endpoint, &input.remote_model).reasoning_effort
}

#[tauri::command]
pub(crate) async fn test_llm_connection(
    app: AppHandle,
    input: TestLlmConnectionInput,
) -> Result<LlmConnectionTestView, Problem> {
    let (config, secrets, custom_entries, presets, probe_slot) = {
        let dictation = state(&app)?;
        (
            dictation.cloud_llm_config.clone(),
            Arc::clone(&dictation.secrets),
            dictation.custom_llms_snapshot(),
            dictation.llm_presets.clone(),
            Arc::clone(&dictation.llm_probe),
        )
    };
    let guard = probe_slot.start();
    tauri::async_runtime::spawn_blocking(move || {
        let credential =
            resolve_probe_credential(&input, &custom_entries, &*secrets).map_err(problem)?;
        let reasoning_effort = resolve_probe_reasoning_effort(&input, &custom_entries, &presets);
        let outcome = test_connection(
            &ConnectionTestRequest {
                endpoint: input.endpoint,
                remote_model: input.remote_model,
                credential,
                reasoning_effort,
            },
            &config,
            guard.token(),
        );
        Ok(LlmConnectionTestView::from_outcome(outcome))
    })
    .await
    .map_err(internal)?
}

#[tauri::command]
pub(crate) fn cancel_llm_connection_test(app: AppHandle) -> Result<(), Problem> {
    state(&app)?.llm_probe.cancel();
    Ok(())
}

#[cfg(test)]
#[path = "probe_tests.rs"]
mod tests;
