//! Wire messages and token accumulator for a token-streaming WebSocket ASR protocol.

use dictation_types::{
    AppError, AppResult, AsrOptions, Language, Languages, RequestRoute, StageTimings, Transcript,
    TranscriptId, TranscriptSegment,
};
use serde::{Deserialize, Serialize};
use tokio_tungstenite::tungstenite::http::StatusCode;
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, Message};

use crate::model_facts::CloudModelSpec;
use crate::protocol::{
    CloseOutcome, ConnectionPlan, ServerEvent, StreamProtocol, collect_hotword_terms,
    format_error_detail, trim_outer_whitespace,
};
use crate::transport::AuthScheme;

/// Mono PCM channel count matching `AsrSession::push_audio`.
const MONO_CHANNELS: u32 = 1;

/// Marker token emitted when a manual finalization request has been flushed.
const FINALIZE_MARKER: &str = "<fin>";

/// Marker token emitted when server-side endpoint detection ends an utterance.
const ENDPOINT_MARKER: &str = "<end>";

const FINALIZE_CONTROL_JSON: &str = r#"{"type":"finalize"}"#;
const KEEPALIVE_CONTROL_JSON: &str = r#"{"type":"keepalive"}"#;

#[derive(Serialize)]
struct StartRequest<'a> {
    model: &'a str,
    audio_format: &'a str,
    sample_rate: u32,
    num_channels: u32,
    language_hints: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    language_hints_strict: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    enable_language_identification: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    context: Option<StartContext>,
}

#[derive(Serialize)]
struct StartContext {
    terms: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
struct StreamToken {
    text: String,
    start_ms: Option<u64>,
    end_ms: Option<u64>,
    confidence: Option<f32>,
    is_final: bool,
    language: Option<Language>,
}

#[derive(Debug, Clone, PartialEq)]
struct TokenUpdate {
    tokens: Option<Vec<StreamToken>>,
    finished: bool,
}

enum ServerMessage {
    Update(TokenUpdate),
    Error(AppError),
}

#[derive(Deserialize)]
struct WireResponse {
    #[serde(default)]
    tokens: Option<Vec<WireToken>>,
    #[serde(default)]
    finished: bool,
    #[serde(default)]
    error_code: Option<u16>,
    #[serde(default)]
    error_type: Option<String>,
    #[serde(default)]
    error_message: Option<String>,
    #[serde(default)]
    request_id: Option<String>,
}

#[derive(Deserialize)]
struct WireToken {
    #[serde(default)]
    text: String,
    #[serde(default)]
    start_ms: Option<u64>,
    #[serde(default)]
    end_ms: Option<u64>,
    #[serde(default)]
    confidence: Option<f32>,
    #[serde(default)]
    is_final: bool,
    #[serde(default)]
    language: Option<String>,
}

pub(crate) struct TokenStreamProtocol {
    endpoint: String,
    start_json: String,
    accumulator: TokenAccumulator,
    finalizing: bool,
    end_of_stream_sent: bool,
}

impl TokenStreamProtocol {
    pub(crate) fn new(spec: &CloudModelSpec, opts: &AsrOptions) -> AppResult<Self> {
        let start_json = build_start_request(spec, opts)?;
        Ok(Self {
            endpoint: spec.endpoint.clone(),
            start_json,
            accumulator: TokenAccumulator::default(),
            finalizing: false,
            end_of_stream_sent: false,
        })
    }
}

impl StreamProtocol for TokenStreamProtocol {
    fn connection_plan(&self) -> AppResult<ConnectionPlan> {
        Ok(ConnectionPlan {
            url: self.endpoint.clone(),
            auth_scheme: AuthScheme::Bearer,
            start_message: Some(Message::Text(self.start_json.clone().into())),
            wait_for_ready: false,
        })
    }

    fn keepalive_message(&self) -> Option<Message> {
        Some(Message::Text(KEEPALIVE_CONTROL_JSON.into()))
    }

    fn begin_finalize(&mut self) -> AppResult<Message> {
        self.finalizing = true;
        self.end_of_stream_sent = false;
        self.accumulator.begin_finalize();
        Ok(Message::Text(FINALIZE_CONTROL_JSON.into()))
    }

    fn handle_text(&mut self, text: &str) -> AppResult<ServerEvent> {
        match parse_server_message(text)? {
            ServerMessage::Error(err) => Ok(ServerEvent::Error(err)),
            ServerMessage::Update(update) => {
                self.accumulator.apply(update);
                if self.accumulator.is_stream_finished() {
                    Ok(ServerEvent::Finished)
                } else if self.finalizing
                    && self.accumulator.is_finalized()
                    && !self.end_of_stream_sent
                {
                    self.end_of_stream_sent = true;
                    Ok(ServerEvent::SendAndContinue(Message::Text(
                        String::new().into(),
                    )))
                } else {
                    Ok(ServerEvent::Continue)
                }
            }
        }
    }

    fn handle_close(&mut self, _frame: Option<&CloseFrame>, finalizing: bool) -> CloseOutcome {
        if finalizing && self.accumulator.is_finalized() {
            return CloseOutcome::Finished;
        }
        let message = if finalizing {
            "remote recognition stream closed before finalizing"
        } else {
            "remote recognition stream closed unexpectedly"
        };
        CloseOutcome::Error(AppError::network(message))
    }

    fn is_finalized(&self) -> bool {
        self.accumulator.is_finalized()
    }

    fn is_stream_finished(&self) -> bool {
        self.accumulator.is_stream_finished()
    }

    fn revision(&self) -> u64 {
        self.accumulator.revision()
    }

    fn build_transcript(
        &self,
        id: TranscriptId,
        languages: Languages,
        audio_duration_ms: u64,
        route: RequestRoute,
        timings: StageTimings,
        is_partial: bool,
    ) -> AppResult<Transcript> {
        self.accumulator.build_transcript(
            id,
            languages,
            audio_duration_ms,
            route,
            timings,
            is_partial,
        )
    }
}

fn build_start_request(spec: &CloudModelSpec, opts: &AsrOptions) -> AppResult<String> {
    let language_hints = spec.language_codes.hint_codes(&opts.languages);
    let terms: Vec<String> =
        collect_hotword_terms(opts, spec.max_context_chars, spec.max_context_terms)
            .into_iter()
            .map(|term| term.canonical.trim().to_owned())
            .collect();
    let context = (!terms.is_empty()).then_some(StartContext { terms });
    let request = StartRequest {
        model: &spec.remote_model,
        audio_format: spec.audio_encoding.as_str(),
        sample_rate: spec.caps.sample_rate_hz,
        num_channels: MONO_CHANNELS,
        language_hints,
        language_hints_strict: spec.language_hints_strict,
        enable_language_identification: opts.per_segment_language.then_some(true),
        context,
    };
    serde_json::to_string(&request)
        .map_err(|err| AppError::internal(format!("failed to encode start request: {err}")))
}

fn parse_server_message(text: &str) -> AppResult<ServerMessage> {
    let response: WireResponse = serde_json::from_str(text).map_err(|err| {
        AppError::asr(format!(
            "remote recognition service sent malformed JSON: {err}"
        ))
    })?;
    if response.error_code.is_some()
        || response.error_type.is_some()
        || response.error_message.is_some()
    {
        return Ok(ServerMessage::Error(map_protocol_error(
            response.error_code,
            response.error_type.as_deref(),
            response.error_message.as_deref(),
            response.request_id.as_deref(),
        )));
    }
    let tokens = response.tokens.map(|items| {
        items
            .into_iter()
            .map(|token| StreamToken {
                text: token.text,
                start_ms: token.start_ms,
                end_ms: token.end_ms,
                confidence: token.confidence,
                is_final: token.is_final,
                language: token
                    .language
                    .as_deref()
                    .and_then(|tag| Language::parse(tag).ok()),
            })
            .collect()
    });
    Ok(ServerMessage::Update(TokenUpdate {
        tokens,
        finished: response.finished,
    }))
}

fn map_protocol_error(
    code: Option<u16>,
    error_type: Option<&str>,
    message: Option<&str>,
    request_id: Option<&str>,
) -> AppError {
    let detail = format_error_detail(code, error_type, message, "request_id", request_id);
    if let Some(kind) = error_type {
        match kind {
            "request_timeout" => return AppError::timeout(detail),
            "limit_exceeded" | "max_concurrent_connections_reached" => {
                return AppError::rate_limited(detail);
            }
            "service_unavailable" | "internal_error" => {
                return AppError::asr(detail).with_retryable(true);
            }
            "unauthenticated" | "permission_denied" | "temp_api_key_session_expired" => {
                return AppError::authentication_failed(detail);
            }
            "invalid_request"
            | "model_not_available"
            | "max_duration_reached"
            | "organization_balance_exhausted"
            | "organization_monthly_budget_exhausted"
            | "project_monthly_budget_exhausted" => {
                return AppError::asr(detail).with_retryable(false);
            }
            _ => {}
        }
    }
    match code.and_then(|c| StatusCode::from_u16(c).ok()) {
        Some(StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) => {
            AppError::authentication_failed(detail)
        }
        Some(StatusCode::REQUEST_TIMEOUT | StatusCode::GATEWAY_TIMEOUT) => {
            AppError::timeout(detail)
        }
        Some(StatusCode::TOO_MANY_REQUESTS) => AppError::rate_limited(detail),
        Some(status) if status.is_server_error() => AppError::asr(detail).with_retryable(true),
        _ => AppError::asr(detail).with_retryable(false),
    }
}

/// Accumulates confirmed tokens across responses and replaces provisional tokens on each update.
#[derive(Debug, Default)]
struct TokenAccumulator {
    final_tokens: Vec<StreamToken>,
    non_final_tokens: Vec<StreamToken>,
    finalized: bool,
    stream_finished: bool,
    revision: u64,
}

impl TokenAccumulator {
    fn revision(&self) -> u64 {
        self.revision
    }

    fn is_finalized(&self) -> bool {
        self.finalized
    }

    fn is_stream_finished(&self) -> bool {
        self.stream_finished
    }

    /// Resets the finalization marker before issuing a new manual finalize control message
    /// so an earlier marker cannot short-circuit the final flush.
    fn begin_finalize(&mut self) {
        if !self.stream_finished {
            self.finalized = false;
        }
    }

    fn apply(&mut self, update: TokenUpdate) {
        let mut changed = false;
        if let Some(tokens) = update.tokens {
            let mut next_non_final = Vec::new();
            for token in tokens {
                if token.text == FINALIZE_MARKER {
                    self.finalized = true;
                    continue;
                }
                if token.text == ENDPOINT_MARKER || token.text.is_empty() {
                    continue;
                }
                if token.is_final {
                    self.final_tokens.push(token);
                    changed = true;
                } else {
                    next_non_final.push(token);
                }
            }
            if next_non_final != self.non_final_tokens {
                self.non_final_tokens = next_non_final;
                changed = true;
            }
        }
        if update.finished {
            self.stream_finished = true;
            self.finalized = true;
            if !self.non_final_tokens.is_empty() {
                self.non_final_tokens.clear();
                changed = true;
            }
        }
        if changed {
            self.revision = self.revision.saturating_add(1);
        }
    }

    fn build_transcript(
        &self,
        id: TranscriptId,
        languages: Languages,
        audio_duration_ms: u64,
        route: RequestRoute,
        timings: StageTimings,
        is_partial: bool,
    ) -> AppResult<Transcript> {
        let mut groups = group_tokens(&self.final_tokens, true);
        if is_partial {
            groups.extend(group_tokens(&self.non_final_tokens, false));
        }
        trim_outer_whitespace(&mut groups, |group| &mut group.text);

        let mut raw_text = String::new();
        let mut segments = Vec::with_capacity(groups.len());
        for group in groups {
            raw_text.push_str(&group.text);
            let mut segment = TranscriptSegment::new(group.text, group.start_ms, group.end_ms)?
                .with_final(group.is_final);
            if let Some(language) = group.language {
                segment = segment.with_language(language);
            }
            if let Some(confidence) = group.confidence {
                segment = segment.with_confidence(confidence);
            }
            segments.push(segment);
        }

        let mut transcript = if is_partial {
            Transcript::partial(id, raw_text, languages)
        } else {
            Transcript::new(id, raw_text, languages)
        };
        transcript.segments = segments;
        transcript.audio_duration_ms = audio_duration_ms;
        transcript.timings = timings;
        transcript.add_route(route);
        Ok(transcript)
    }
}

struct TokenGroup {
    text: String,
    start_ms: u64,
    end_ms: u64,
    language: Option<Language>,
    confidence: Option<f32>,
    is_final: bool,
}

fn group_tokens(tokens: &[StreamToken], is_final: bool) -> Vec<TokenGroup> {
    let mut groups: Vec<TokenGroup> = Vec::new();
    let mut index = 0;
    while index < tokens.len() {
        let language = tokens[index].language.clone();
        let mut text = String::new();
        let mut min_start: Option<u64> = None;
        let mut max_end: Option<u64> = None;
        let mut conf_sum = 0.0f64;
        let mut conf_count = 0u64;

        while index < tokens.len() && tokens[index].language == language {
            let token = &tokens[index];
            text.push_str(&token.text);
            if let Some(start) = token.start_ms {
                min_start = Some(min_start.map_or(start, |cur| cur.min(start)));
            }
            if let Some(end) = token.end_ms {
                max_end = Some(max_end.map_or(end, |cur| cur.max(end)));
            }
            if let Some(conf) = token.confidence
                && conf.is_finite()
            {
                conf_sum += f64::from(conf.clamp(0.0, 1.0));
                conf_count += 1;
            }
            index += 1;
        }

        let start_ms = min_start.unwrap_or(0);
        let end_ms = max_end.unwrap_or(start_ms).max(start_ms);
        let confidence = (conf_count > 0).then(|| (conf_sum / conf_count as f64) as f32);
        groups.push(TokenGroup {
            text,
            start_ms,
            end_ms,
            language,
            confidence,
            is_final,
        });
    }
    groups
}
