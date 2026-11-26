//! Chat-completions HTTP request encoding, JSON and SSE response decoding, and error mapping.

use std::collections::VecDeque;

use dictation_types::{AppError, AppResult, LlmChunk, LlmRequest, LlmRole, TokenUsage};
use serde::{Deserialize, Serialize};

use crate::errors::{WireErrorField, clean_text, map_in_band_error};
use crate::model_facts::CloudLlmSpec;

const SSE_DONE_SENTINEL: &str = "[DONE]";
const PROBE_USER_MESSAGE: &str = "Reply with OK.";

#[derive(Serialize)]
struct ChatCompletionRequest<'a> {
    model: &'a str,
    messages: Vec<WireMessage<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_tokens: Option<u32>,
    stream: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_effort: Option<&'a str>,
}

#[derive(Serialize)]
struct WireMessage<'a> {
    role: &'static str,
    content: &'a str,
}

fn wire_role(role: LlmRole) -> &'static str {
    match role {
        LlmRole::System => "system",
        LlmRole::User => "user",
        LlmRole::Assistant => "assistant",
    }
}

/// Validates `req` and encodes the minimal JSON payload containing only the remote model name,
/// conversation messages, and explicit generation controls.
pub(crate) fn encode_request(
    expected_model_id: &dictation_types::ModelId,
    spec: &CloudLlmSpec,
    req: &LlmRequest,
    stream: bool,
) -> AppResult<Vec<u8>> {
    if let Some(wanted) = &req.model_id
        && wanted != expected_model_id
    {
        return Err(AppError::validation(format!(
            "this engine serves model {expected_model_id}, not {wanted}"
        )));
    }
    if req.messages.is_empty() {
        return Err(AppError::validation(
            "LLM request must contain at least one message",
        ));
    }
    if let Some(temperature) = req.temperature
        && (!temperature.is_finite() || temperature < 0.0)
    {
        return Err(AppError::validation(
            "LLM temperature must be a finite non-negative number",
        ));
    }
    if req.max_tokens == Some(0) {
        return Err(AppError::validation(
            "LLM max_tokens must be greater than zero when specified",
        ));
    }
    let payload = ChatCompletionRequest {
        model: &spec.remote_model,
        messages: req
            .messages
            .iter()
            .map(|msg| WireMessage {
                role: wire_role(msg.role),
                content: &msg.content,
            })
            .collect(),
        temperature: req.temperature,
        max_tokens: req.max_tokens,
        stream,
        reasoning_effort: spec.reasoning_effort.as_deref(),
    };
    serde_json::to_vec(&payload)
        .map_err(|err| AppError::internal(format!("failed to serialize chat request: {err}")))
}

/// Encodes a minimal single-turn non-streaming probe request using the same request fields as
/// normal completions (no synthetic `max_tokens`), relying on a tiny prompt to bound output.
pub(crate) fn encode_probe_request(
    remote_model: &str,
    reasoning_effort: Option<&str>,
) -> AppResult<Vec<u8>> {
    let payload = ChatCompletionRequest {
        model: remote_model,
        messages: vec![WireMessage {
            role: "user",
            content: PROBE_USER_MESSAGE,
        }],
        temperature: None,
        max_tokens: None,
        stream: false,
        reasoning_effort,
    };
    serde_json::to_vec(&payload)
        .map_err(|err| AppError::internal(format!("failed to serialize probe request: {err}")))
}

#[derive(Deserialize)]
struct WireUsage {
    #[serde(default)]
    prompt_tokens: Option<u32>,
    #[serde(default)]
    completion_tokens: Option<u32>,
    #[serde(default)]
    total_tokens: Option<u32>,
}

impl From<WireUsage> for TokenUsage {
    fn from(usage: WireUsage) -> Self {
        let prompt_tokens = usage.prompt_tokens.unwrap_or(0);
        let completion_tokens = usage.completion_tokens.unwrap_or(0);
        let total_tokens = usage
            .total_tokens
            .unwrap_or_else(|| prompt_tokens.saturating_add(completion_tokens));
        Self {
            prompt_tokens,
            completion_tokens,
            total_tokens,
        }
    }
}

#[derive(Deserialize)]
struct ChatCompletionResponse {
    #[serde(default)]
    choices: Vec<ResponseChoice>,
    #[serde(default)]
    usage: Option<WireUsage>,
    #[serde(default)]
    error: Option<WireErrorField>,
}

#[derive(Deserialize)]
struct ResponseChoice {
    #[serde(default)]
    index: u32,
    #[serde(default)]
    message: Option<ResponseMessage>,
    #[serde(default)]
    finish_reason: Option<String>,
}

#[derive(Deserialize)]
struct ResponseMessage {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    refusal: Option<String>,
}

/// Parses a standard non-streaming JSON chat-completion response into a single final chunk.
pub(crate) fn decode_completion_response(body: &[u8]) -> AppResult<LlmChunk> {
    let parsed: ChatCompletionResponse = serde_json::from_slice(body).map_err(|err| {
        AppError::llm(format!("cloud LLM returned malformed JSON response: {err}"))
    })?;
    if let Some(error) = parsed.error {
        return Err(map_in_band_error(error));
    }
    let choice = parsed
        .choices
        .iter()
        .find(|choice| choice.index == 0)
        .or_else(|| parsed.choices.first())
        .ok_or_else(|| AppError::llm("cloud LLM response contained no choices"))?;
    let message = choice
        .message
        .as_ref()
        .ok_or_else(|| AppError::llm("cloud LLM response choice contained no message"))?;
    if let Some(refusal) = clean_text(message.refusal.as_deref()) {
        return Err(AppError::llm(format!(
            "cloud LLM refused the request: {refusal}"
        )));
    }
    let truncated = is_length_finish_reason(choice.finish_reason.as_deref());
    Ok(LlmChunk {
        delta: message.content.clone().unwrap_or_default(),
        is_final: true,
        usage: parsed.usage.map(TokenUsage::from),
        truncated,
    })
}

fn is_length_finish_reason(reason: Option<&str>) -> bool {
    reason.is_some_and(|value| value.trim().eq_ignore_ascii_case("length"))
}

#[derive(Deserialize)]
struct ChatCompletionChunk {
    #[serde(default)]
    choices: Vec<ChunkChoice>,
    #[serde(default)]
    usage: Option<WireUsage>,
    #[serde(default)]
    error: Option<WireErrorField>,
}

#[derive(Deserialize)]
struct ChunkChoice {
    #[serde(default)]
    index: u32,
    #[serde(default)]
    delta: Option<ChunkDelta>,
    #[serde(default)]
    finish_reason: Option<String>,
}

#[derive(Deserialize)]
struct ChunkDelta {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    refusal: Option<String>,
}

/// Incremental Server-Sent Events decoder for chat-completions streams.
///
/// Buffers raw bytes until line boundaries so multi-byte UTF-8 characters split across TCP
/// segments decode cleanly without corruption.
#[derive(Default)]
pub(crate) struct SseDecoder {
    line_buf: Vec<u8>,
    event_data: Vec<String>,
    queued: VecDeque<AppResult<LlmChunk>>,
    last_usage: Option<TokenUsage>,
    saw_finish_reason: bool,
    truncated: bool,
    finished: bool,
}

impl SseDecoder {
    pub(crate) fn push_bytes(&mut self, bytes: &[u8]) {
        if self.finished {
            return;
        }
        for &byte in bytes {
            if byte == b'\n' {
                if self.line_buf.last() == Some(&b'\r') {
                    self.line_buf.pop();
                }
                let raw_line = std::mem::take(&mut self.line_buf);
                self.handle_line(&raw_line);
                if self.finished {
                    break;
                }
            } else {
                self.line_buf.push(byte);
            }
        }
    }

    pub(crate) fn finish(&mut self) {
        if self.finished {
            return;
        }
        if !self.line_buf.is_empty() {
            if self.line_buf.last() == Some(&b'\r') {
                self.line_buf.pop();
            }
            let raw_line = std::mem::take(&mut self.line_buf);
            self.handle_line(&raw_line);
        }
        if !self.finished && !self.event_data.is_empty() {
            self.dispatch_event();
        }
        if !self.finished {
            self.finished = true;
            if self.saw_finish_reason {
                self.queued.push_back(Ok(LlmChunk {
                    delta: String::new(),
                    is_final: true,
                    usage: self.last_usage.take(),
                    truncated: self.truncated,
                }));
            } else {
                self.queued.push_back(Err(AppError::network(
                    "cloud LLM stream ended before completion",
                )));
            }
        }
    }

    pub(crate) fn pop(&mut self) -> Option<AppResult<LlmChunk>> {
        self.queued.pop_front()
    }

    pub(crate) fn is_finished(&self) -> bool {
        self.finished
    }

    pub(crate) fn abort(&mut self) {
        self.finished = true;
        self.line_buf.clear();
        self.event_data.clear();
        self.queued.clear();
    }

    fn handle_line(&mut self, raw_line: &[u8]) {
        if raw_line.is_empty() {
            if !self.event_data.is_empty() {
                self.dispatch_event();
            }
            return;
        }
        if raw_line.first() == Some(&b':') {
            return;
        }
        let Ok(line) = std::str::from_utf8(raw_line) else {
            self.fail(AppError::llm("cloud LLM stream contained invalid UTF-8"));
            return;
        };
        if let Some(rest) = line.strip_prefix("data:") {
            let value = rest.strip_prefix(' ').unwrap_or(rest);
            self.event_data.push(value.to_owned());
        }
    }

    fn dispatch_event(&mut self) {
        let payload = self.event_data.join("\n");
        self.event_data.clear();
        let trimmed = payload.trim();
        if trimmed.is_empty() {
            return;
        }
        if trimmed == SSE_DONE_SENTINEL {
            self.finished = true;
            self.queued.push_back(Ok(LlmChunk {
                delta: String::new(),
                is_final: true,
                usage: self.last_usage.take(),
                truncated: self.truncated,
            }));
            return;
        }
        let parsed: ChatCompletionChunk = match serde_json::from_str(trimmed) {
            Ok(chunk) => chunk,
            Err(err) => {
                self.fail(AppError::llm(format!(
                    "cloud LLM streamed malformed JSON chunk: {err}"
                )));
                return;
            }
        };
        if let Some(error) = parsed.error {
            self.fail(map_in_band_error(error));
            return;
        }
        if let Some(usage) = parsed.usage {
            self.last_usage = Some(TokenUsage::from(usage));
        }
        let choice = parsed
            .choices
            .iter()
            .find(|choice| choice.index == 0)
            .or_else(|| parsed.choices.first());
        let Some(choice) = choice else {
            return;
        };
        if let Some(reason) = choice
            .finish_reason
            .as_deref()
            .map(str::trim)
            .filter(|reason| !reason.is_empty())
        {
            self.saw_finish_reason = true;
            if is_length_finish_reason(Some(reason)) {
                self.truncated = true;
            }
        }
        let Some(delta) = choice.delta.as_ref() else {
            return;
        };
        if let Some(refusal) = clean_text(delta.refusal.as_deref()) {
            self.fail(AppError::llm(format!(
                "cloud LLM refused the request: {refusal}"
            )));
            return;
        }
        if let Some(content) = delta.content.as_ref()
            && !content.is_empty()
        {
            self.queued.push_back(Ok(LlmChunk {
                delta: content.clone(),
                is_final: false,
                usage: None,
                truncated: false,
            }));
        }
    }

    fn fail(&mut self, error: AppError) {
        self.finished = true;
        self.queued.push_back(Err(error));
    }
}
