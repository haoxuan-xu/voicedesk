//! Wire messages and segment accumulator for a query-configured WebSocket ASR protocol.

use dictation_types::{
    AppError, AppResult, AsrOptions, Language, Languages, RequestRoute, StageTimings, Transcript,
    TranscriptId, TranscriptSegment,
};
use serde::Deserialize;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, Message};
use url::Url;

use crate::model_facts::{AudioEncoding, CloudModelSpec};
use crate::pcm::seconds_to_ms;
use crate::protocol::{
    CloseOutcome, ConnectionPlan, ServerEvent, StreamProtocol, collect_hotword_terms,
    format_error_detail,
};
use crate::transport::AuthScheme;

const CLOSE_STREAM_CONTROL_JSON: &str = r#"{"type":"CloseStream"}"#;
const KEEPALIVE_CONTROL_JSON: &str = r#"{"type":"KeepAlive"}"#;

#[derive(Deserialize)]
struct WireMessage {
    #[serde(rename = "type", default)]
    msg_type: Option<String>,
    #[serde(default)]
    start: Option<f64>,
    #[serde(default)]
    duration: Option<f64>,
    #[serde(default)]
    is_final: Option<bool>,
    #[serde(default)]
    channel: Option<WireChannel>,
    #[serde(default)]
    variant: Option<String>,
    #[serde(default)]
    code: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    message: Option<String>,
    #[serde(default)]
    err_code: Option<String>,
    #[serde(default)]
    err_msg: Option<String>,
    #[serde(default)]
    request_id: Option<String>,
}

#[derive(Deserialize)]
struct WireChannel {
    #[serde(default)]
    alternatives: Vec<WireAlternative>,
}

#[derive(Deserialize)]
struct WireAlternative {
    #[serde(default)]
    transcript: String,
    #[serde(default)]
    confidence: Option<f32>,
    #[serde(default)]
    languages: Vec<String>,
    #[serde(default)]
    words: Vec<WireWord>,
}

#[derive(Deserialize)]
struct WireWord {
    #[serde(default)]
    end: Option<f64>,
    #[serde(default)]
    language: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
struct ResultSegment {
    text: String,
    start_ms: u64,
    end_ms: u64,
    language: Option<Language>,
    confidence: Option<f32>,
}

pub(crate) struct QueryStreamProtocol {
    connect_url: String,
    final_segments: Vec<ResultSegment>,
    provisional_segment: Option<ResultSegment>,
    finalizing: bool,
    finalized: bool,
    stream_finished: bool,
    revision: u64,
}

impl QueryStreamProtocol {
    pub(crate) fn new(spec: &CloudModelSpec, opts: &AsrOptions) -> AppResult<Self> {
        let connect_url = build_connect_url(spec, opts)?;
        Ok(Self {
            connect_url,
            final_segments: Vec::new(),
            provisional_segment: None,
            finalizing: false,
            finalized: false,
            stream_finished: false,
            revision: 0,
        })
    }

    fn apply_results(&mut self, msg: WireMessage) {
        let Some(alternative) = msg
            .channel
            .and_then(|channel| channel.alternatives.into_iter().next())
        else {
            return;
        };

        let text = alternative.transcript.trim().to_owned();
        let start_secs = msg.start.unwrap_or(0.0);
        let duration_secs = msg.duration.unwrap_or(0.0);
        let start_ms = seconds_to_ms(start_secs);
        let max_word_end_ms = alternative
            .words
            .iter()
            .filter_map(|word| word.end)
            .map(seconds_to_ms)
            .max();
        let end_ms = if duration_secs > 0.0 {
            seconds_to_ms(start_secs + duration_secs)
        } else {
            max_word_end_ms.unwrap_or(start_ms)
        }
        .max(start_ms);

        let language = alternative
            .languages
            .iter()
            .find_map(|tag| Language::parse(tag).ok())
            .or_else(|| {
                alternative
                    .words
                    .iter()
                    .filter_map(|word| word.language.as_deref())
                    .find_map(|tag| Language::parse(tag).ok())
            });
        let confidence = alternative
            .confidence
            .filter(|value| value.is_finite())
            .map(|value| value.clamp(0.0, 1.0));

        let is_final = msg.is_final.unwrap_or(false);
        let mut changed = false;

        if is_final {
            if self.provisional_segment.take().is_some() {
                changed = true;
            }
            if !text.is_empty() {
                self.final_segments.push(ResultSegment {
                    text,
                    start_ms,
                    end_ms,
                    language,
                    confidence,
                });
                changed = true;
            }
        } else {
            let next = (!text.is_empty()).then_some(ResultSegment {
                text,
                start_ms,
                end_ms,
                language,
                confidence,
            });
            if next != self.provisional_segment {
                self.provisional_segment = next;
                changed = true;
            }
        }

        if changed {
            self.revision = self.revision.saturating_add(1);
        }
    }
}

impl StreamProtocol for QueryStreamProtocol {
    fn connection_plan(&self) -> AppResult<ConnectionPlan> {
        Ok(ConnectionPlan {
            url: self.connect_url.clone(),
            auth_scheme: AuthScheme::Token,
            start_message: None,
            wait_for_ready: false,
        })
    }

    fn keepalive_message(&self) -> Option<Message> {
        Some(Message::Text(KEEPALIVE_CONTROL_JSON.into()))
    }

    fn begin_finalize(&mut self) -> AppResult<Message> {
        self.finalizing = true;
        Ok(Message::Text(CLOSE_STREAM_CONTROL_JSON.into()))
    }

    fn handle_text(&mut self, text: &str) -> AppResult<ServerEvent> {
        let msg: WireMessage = serde_json::from_str(text).map_err(|err| {
            AppError::asr(format!(
                "remote recognition service sent malformed JSON: {err}"
            ))
        })?;

        if msg.err_code.is_some() || msg.err_msg.is_some() {
            return Ok(ServerEvent::Error(map_protocol_error(
                msg.err_code.as_deref(),
                msg.err_msg.as_deref(),
                msg.request_id.as_deref(),
            )));
        }

        match msg.msg_type.as_deref() {
            Some("Results") => {
                self.apply_results(msg);
                Ok(ServerEvent::Continue)
            }
            Some("Metadata") => {
                if self.finalizing {
                    self.stream_finished = true;
                    self.finalized = true;
                    if self.provisional_segment.take().is_some() {
                        self.revision = self.revision.saturating_add(1);
                    }
                    Ok(ServerEvent::Finished)
                } else {
                    Ok(ServerEvent::Continue)
                }
            }
            Some("Error") => {
                if msg.variant.as_deref() == Some("SchemaError") {
                    return Ok(ServerEvent::Continue);
                }
                let kind = msg.code.as_deref().or(msg.variant.as_deref());
                let detail = msg.description.as_deref().or(msg.message.as_deref());
                Ok(ServerEvent::Error(map_protocol_error(
                    kind,
                    detail,
                    msg.request_id.as_deref(),
                )))
            }
            Some("ConfigureFailure") => Ok(ServerEvent::Error(map_protocol_error(
                msg.code.as_deref(),
                msg.description.as_deref(),
                msg.request_id.as_deref(),
            ))),
            Some("UtteranceEnd" | "SpeechStarted" | "ConfigureSuccess") => {
                Ok(ServerEvent::Continue)
            }
            Some(_) => Ok(ServerEvent::Continue),
            None => Err(AppError::asr(
                "remote recognition service sent JSON without a message type",
            )),
        }
    }

    fn handle_close(&mut self, frame: Option<&CloseFrame>, finalizing: bool) -> CloseOutcome {
        if finalizing && self.finalized {
            return CloseOutcome::Finished;
        }
        if let Some(frame) = frame {
            let reason = frame.reason.as_str().trim();
            let detail = if reason.is_empty() {
                format!("remote recognition closed with code {}", frame.code)
            } else {
                format!(
                    "remote recognition closed with code {}: {reason}",
                    frame.code
                )
            };
            let upper = reason.to_ascii_uppercase();
            if frame.code == CloseCode::Policy || upper.contains("DATA-0000") {
                return CloseOutcome::Error(AppError::asr(detail).with_retryable(false));
            }
            if frame.code == CloseCode::Error {
                if upper.contains("NET-0001")
                    || upper.contains("NET-0002")
                    || upper.contains("TIMEOUT")
                {
                    return CloseOutcome::Error(AppError::timeout(detail));
                }
                return CloseOutcome::Error(AppError::asr(detail).with_retryable(true));
            }
        }
        let message = if finalizing {
            "remote recognition stream closed before finalizing"
        } else {
            "remote recognition stream closed unexpectedly"
        };
        CloseOutcome::Error(AppError::network(message))
    }

    fn is_finalized(&self) -> bool {
        self.finalized
    }

    fn is_stream_finished(&self) -> bool {
        self.stream_finished
    }

    fn revision(&self) -> u64 {
        self.revision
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
        let mut segments = Vec::with_capacity(
            self.final_segments.len()
                + usize::from(is_partial && self.provisional_segment.is_some()),
        );
        for item in &self.final_segments {
            segments.push(to_transcript_segment(item, true)?);
        }
        if is_partial && let Some(item) = &self.provisional_segment {
            segments.push(to_transcript_segment(item, false)?);
        }

        let raw_text = segments
            .iter()
            .map(|seg| seg.text.as_str())
            .collect::<Vec<_>>()
            .join(" ");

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

fn to_transcript_segment(item: &ResultSegment, is_final: bool) -> AppResult<TranscriptSegment> {
    let mut segment =
        TranscriptSegment::new(item.text.clone(), item.start_ms, item.end_ms)?.with_final(is_final);
    if let Some(language) = &item.language {
        segment = segment.with_language(language.clone());
    }
    if let Some(confidence) = item.confidence {
        segment = segment.with_confidence(confidence);
    }
    Ok(segment)
}

fn wire_encoding(encoding: AudioEncoding) -> AppResult<&'static str> {
    match encoding {
        AudioEncoding::PcmS16Le => Ok("linear16"),
        AudioEncoding::PcmF32Le => Ok("linear32"),
        other => Err(AppError::validation(format!(
            "query-stream-ws does not support audioFormat '{}'",
            other.as_str()
        ))),
    }
}

fn build_connect_url(spec: &CloudModelSpec, opts: &AsrOptions) -> AppResult<String> {
    let mut url = Url::parse(&spec.endpoint)
        .map_err(|err| AppError::validation(format!("invalid WebSocket endpoint: {err}")))?;
    let encoding = wire_encoding(spec.audio_encoding)?;
    let sample_rate = spec.caps.sample_rate_hz.to_string();
    let language_hints = spec.language_codes.hint_codes(&opts.languages);
    let hotwords = collect_hotword_terms(opts, spec.max_context_chars, spec.max_context_terms);

    {
        let mut pairs = url.query_pairs_mut();
        pairs.append_pair("model", &spec.remote_model);
        pairs.append_pair("encoding", encoding);
        pairs.append_pair("sample_rate", &sample_rate);
        pairs.append_pair("channels", "1");
        if opts.streaming {
            pairs.append_pair("interim_results", "true");
        }
        if let Some(punctuate) = spec.punctuate {
            pairs.append_pair("punctuate", if punctuate { "true" } else { "false" });
        }
        if let Some(smart_format) = spec.smart_format {
            pairs.append_pair("smart_format", if smart_format { "true" } else { "false" });
        }
        if language_hints.len() == 1 && !opts.per_segment_language {
            pairs.append_pair("language", &language_hints[0]);
        } else {
            pairs.append_pair("language", "multi");
            for code in &language_hints {
                pairs.append_pair("language_hint", code);
            }
        }
        for term in hotwords {
            pairs.append_pair("keyterm", term.canonical.trim());
        }
    }

    Ok(url.into())
}

fn map_protocol_error(
    error_type: Option<&str>,
    message: Option<&str>,
    request_id: Option<&str>,
) -> AppError {
    let detail = format_error_detail(None, error_type, message, "request_id", request_id);
    if let Some(kind) = error_type {
        let upper = kind.trim().to_ascii_uppercase();
        if upper.contains("INVALID_AUTH")
            || upper.contains("UNAUTHORIZED")
            || upper.contains("UNAUTHENTICATED")
            || upper.contains("FORBIDDEN")
        {
            return AppError::authentication_failed(detail);
        }
        if upper.contains("TOO_MANY_REQUESTS") || upper.contains("RATE_LIMIT") {
            return AppError::rate_limited(detail);
        }
        if upper.contains("TIMEOUT") {
            return AppError::timeout(detail);
        }
        if upper.contains("INTERNAL_ERROR") || upper.contains("SERVICE_UNAVAILABLE") {
            return AppError::asr(detail).with_retryable(true);
        }
    }
    AppError::asr(detail).with_retryable(false)
}
