//! Wire message encoding, decoding, and error mapping for the duplex task WebSocket protocol.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use dictation_types::{AppError, AppResult, AsrOptions};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::config::CloudAsrConfig;
use crate::model_facts::CloudModelSpec;
use crate::protocol::{collect_hotword_terms, format_error_detail};
use crate::transport::crypto_provider;

/// Length in bytes of a 128-bit client-generated task identifier.
const TASK_ID_BYTES: usize = 16;

/// Upper bound of the regular per-term hotword weight scale supported by the duplex task API.
const MAX_REGULAR_HOTWORD_WEIGHT: u32 = 5;

#[derive(Serialize)]
struct RunTaskParameters<'a> {
    format: &'a str,
    sample_rate: u32,
    heartbeat: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    language_hints: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    vocabulary: Option<BTreeMap<String, u32>>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ServerEnvelope {
    header: Option<ServerHeader>,
    payload: Option<ServerPayload>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ServerHeader {
    event: Option<String>,
    task_id: Option<String>,
    error_code: Option<String>,
    error_message: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ServerPayload {
    output: Option<ServerOutput>,
    usage: Option<WireUsage>,
    message: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ServerOutput {
    sentence: Option<WireSentence>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(crate) struct WireSentence {
    pub sentence_id: Option<u64>,
    pub begin_time: Option<i64>,
    pub end_time: Option<i64>,
    pub text: String,
    pub sentence_end: Option<bool>,
    pub heartbeat: Option<bool>,
    pub words: Vec<WireWord>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(crate) struct WireWord {
    pub end_time: Option<i64>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub(crate) struct WireUsage {
    pub input_tokens: Option<u32>,
    pub output_tokens: Option<u32>,
    pub total_tokens: Option<u32>,
}

pub(crate) enum ParsedTaskEvent {
    TaskStarted,
    ResultGenerated {
        sentence: Option<WireSentence>,
        usage: Option<WireUsage>,
    },
    TaskFinished {
        usage: Option<WireUsage>,
    },
    TaskFailed(AppError),
    Ignored,
}

pub(crate) fn generate_task_id() -> AppResult<String> {
    let mut bytes = [0u8; TASK_ID_BYTES];
    crypto_provider()
        .secure_random
        .fill(&mut bytes)
        .map_err(|_| AppError::internal("failed to generate random task identifier"))?;
    let mut id = String::with_capacity(TASK_ID_BYTES * 2);
    for byte in bytes {
        let _ = write!(&mut id, "{byte:02x}");
    }
    Ok(id)
}

pub(crate) fn build_run_task_json(
    spec: &CloudModelSpec,
    config: &CloudAsrConfig,
    opts: &AsrOptions,
    task_id: &str,
) -> AppResult<String> {
    let language_hints = spec.language_codes.hint_codes(&opts.languages);
    let hotwords = collect_hotword_terms(opts, spec.max_context_chars, spec.max_context_terms);
    let vocabulary = if hotwords.is_empty() {
        None
    } else {
        let mut map = BTreeMap::new();
        for term in hotwords {
            map.insert(
                term.canonical.trim().to_owned(),
                hotword_weight(term.weight, config.default_hotword_weight),
            );
        }
        Some(map)
    };

    let parameters = RunTaskParameters {
        format: "pcm",
        sample_rate: spec.caps.sample_rate_hz,
        heartbeat: true,
        language_hints,
        vocabulary,
    };
    let parameters_value = serde_json::to_value(parameters).map_err(|err| {
        AppError::internal(format!("failed to encode run-task parameters: {err}"))
    })?;
    Ok(json!({
        "header": {
            "action": "run-task",
            "task_id": task_id,
            "streaming": "duplex",
        },
        "payload": {
            "task_group": "audio",
            "task": "asr",
            "function": "recognition",
            "model": spec.remote_model,
            "parameters": parameters_value,
            "input": {},
        },
    })
    .to_string())
}

pub(crate) fn build_finish_task_json(task_id: &str) -> String {
    json!({
        "header": {
            "action": "finish-task",
            "task_id": task_id,
            "streaming": "duplex",
        },
        "payload": {
            "input": {},
        },
    })
    .to_string()
}

pub(crate) fn parse_server_event(text: &str) -> AppResult<ParsedTaskEvent> {
    let envelope: ServerEnvelope = serde_json::from_str(text).map_err(|err| {
        AppError::asr(format!(
            "remote recognition service sent malformed JSON: {err}"
        ))
    })?;
    let Some(header) = envelope.header else {
        return Err(AppError::asr(
            "remote recognition service sent JSON without a header",
        ));
    };
    let Some(event) = header.event.as_deref() else {
        return Err(AppError::asr(
            "remote recognition service sent JSON without an event name",
        ));
    };

    match event {
        "task-started" => Ok(ParsedTaskEvent::TaskStarted),
        "result-generated" => {
            let (sentence, usage) = match envelope.payload {
                Some(payload) => (
                    payload.output.and_then(|output| output.sentence),
                    payload.usage,
                ),
                None => (None, None),
            };
            Ok(ParsedTaskEvent::ResultGenerated { sentence, usage })
        }
        "task-finished" => Ok(ParsedTaskEvent::TaskFinished {
            usage: envelope.payload.and_then(|payload| payload.usage),
        }),
        "task-failed" | "error" => {
            let payload_msg = envelope.payload.and_then(|payload| payload.message);
            let message = header.error_message.as_deref().or(payload_msg.as_deref());
            Ok(ParsedTaskEvent::TaskFailed(map_task_error(
                header.error_code.as_deref(),
                message,
                header.task_id.as_deref(),
            )))
        }
        _ => Ok(ParsedTaskEvent::Ignored),
    }
}

fn hotword_weight(term_weight: Option<f32>, default_weight: u32) -> u32 {
    let fallback = default_weight.clamp(1, MAX_REGULAR_HOTWORD_WEIGHT);
    match term_weight {
        Some(value) if value.is_finite() => {
            let rounded = value.round();
            if rounded <= 1.0 {
                1
            } else if rounded >= MAX_REGULAR_HOTWORD_WEIGHT as f32 {
                MAX_REGULAR_HOTWORD_WEIGHT
            } else {
                rounded as u32
            }
        }
        _ => fallback,
    }
}

fn map_task_error(
    error_code: Option<&str>,
    message: Option<&str>,
    task_id: Option<&str>,
) -> AppError {
    let detail = format_error_detail(None, error_code, message, "task_id", task_id);
    if let Some(code) = error_code {
        let lower = code.trim().to_ascii_lowercase();
        if lower.starts_with("throttling")
            || matches!(
                lower.as_str(),
                "limitrequests"
                    | "limit_requests"
                    | "limit_burst_rate"
                    | "resourceexhausted"
                    | "insufficient_quota"
                    | "toomanyrequests"
            )
        {
            return AppError::rate_limited(detail);
        }
        if lower.contains("timeout") {
            return AppError::timeout(detail);
        }
        const AUTH_SUBCODES: &[&str] = &[
            "invalidapikey",
            "invalid_api_key",
            "accessdenied",
            "access_denied",
            "notauthorised",
            "unauthorized",
        ];
        if AUTH_SUBCODES.iter().any(|needle| lower.contains(needle)) {
            return AppError::authentication_failed(detail);
        }
        const NON_RETRYABLE_SUBCODES: &[&str] = &[
            "invalidparameter",
            "arrearage",
            "notfound",
            "unsupported",
            "invalidrequest",
            "invalid_request",
        ];
        if NON_RETRYABLE_SUBCODES
            .iter()
            .any(|needle| lower.contains(needle))
        {
            return AppError::asr(detail).with_retryable(false);
        }
        if lower.starts_with("serviceunavailable")
            || lower.starts_with("internalerror")
            || lower.starts_with("internal_error")
        {
            return AppError::asr(detail).with_retryable(true);
        }
    }
    AppError::asr(detail).with_retryable(false)
}
