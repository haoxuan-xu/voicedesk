//! Protocol abstraction shared by the streaming session worker and concrete wire adapters.

use dictation_types::{
    AppError, AppResult, AsrOptions, Languages, RequestRoute, StageTimings, Term, Transcript,
    TranscriptId,
};
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, Message};

use crate::config::CloudAsrConfig;
use crate::model_facts::{CloudModelSpec, ProtocolKind};
use crate::query_stream::QueryStreamProtocol;
use crate::task_duplex::TaskDuplexProtocol;
use crate::token_stream::TokenStreamProtocol;
use crate::transport::AuthScheme;

/// Connection target, authentication scheme, and optional startup handshake frame.
pub(crate) struct ConnectionPlan {
    pub url: String,
    pub auth_scheme: AuthScheme,
    pub start_message: Option<Message>,
    /// When `true`, session startup waits until [`StreamProtocol::is_ready`] becomes `true`.
    pub wait_for_ready: bool,
}

/// Result of handling an incoming server text frame.
pub(crate) enum ServerEvent {
    Continue,
    SendAndContinue(Message),
    Finished,
    Error(AppError),
}

/// Result of handling a WebSocket close frame or EOF.
pub(crate) enum CloseOutcome {
    Finished,
    Error(AppError),
}

/// Wire-protocol adapter driven by the shared single-thread async session worker.
pub(crate) trait StreamProtocol: Send {
    fn connection_plan(&self) -> AppResult<ConnectionPlan>;

    fn is_ready(&self) -> bool {
        true
    }

    fn keepalive_message(&self) -> Option<Message>;

    fn encode_audio_frame(&self, pcm_bytes: Vec<u8>) -> Message {
        Message::Binary(pcm_bytes.into())
    }

    fn begin_finalize(&mut self) -> AppResult<Message>;

    fn handle_text(&mut self, text: &str) -> AppResult<ServerEvent>;

    fn handle_close(&mut self, frame: Option<&CloseFrame>, finalizing: bool) -> CloseOutcome;

    fn is_finalized(&self) -> bool;

    fn is_stream_finished(&self) -> bool;

    fn revision(&self) -> u64;

    fn build_transcript(
        &self,
        id: TranscriptId,
        languages: Languages,
        audio_duration_ms: u64,
        route: RequestRoute,
        timings: StageTimings,
        is_partial: bool,
    ) -> AppResult<Transcript>;
}

pub(crate) fn build_protocol(
    spec: &CloudModelSpec,
    config: &CloudAsrConfig,
    opts: &AsrOptions,
) -> AppResult<Box<dyn StreamProtocol>> {
    match spec.protocol {
        ProtocolKind::TokenStreamWs => Ok(Box::new(TokenStreamProtocol::new(spec, opts)?)),
        ProtocolKind::QueryStreamWs => Ok(Box::new(QueryStreamProtocol::new(spec, opts)?)),
        ProtocolKind::TaskDuplexWs => Ok(Box::new(TaskDuplexProtocol::new(spec, config, opts)?)),
    }
}

/// Collects enabled, non-blank, deduplicated dictionary terms within optional character and
/// term-count limits.
pub(crate) fn collect_hotword_terms(
    opts: &AsrOptions,
    max_chars: Option<usize>,
    max_terms: Option<usize>,
) -> Vec<&Term> {
    let mut selected: Vec<(&Term, &str)> = Vec::new();
    let mut used_chars = 0usize;
    for term in opts.hotwords.iter().filter(|term| term.enabled) {
        if let Some(limit) = max_terms
            && selected.len() >= limit
        {
            break;
        }
        let word = term.canonical.trim();
        if word.is_empty() || selected.iter().any(|(_, existing)| *existing == word) {
            continue;
        }
        let len = word.chars().count();
        if let Some(budget) = max_chars
            && used_chars.saturating_add(len) > budget
        {
            continue;
        }
        used_chars = used_chars.saturating_add(len);
        selected.push((term, word));
    }
    selected.into_iter().map(|(term, _)| term).collect()
}

pub(crate) fn format_error_detail(
    code: Option<u16>,
    error_type: Option<&str>,
    message: Option<&str>,
    correlation_label: &str,
    correlation_id: Option<&str>,
) -> String {
    let mut parts = Vec::new();
    if let Some(code) = code {
        parts.push(format!("code {code}"));
    }
    if let Some(kind) = error_type.map(str::trim).filter(|kind| !kind.is_empty()) {
        parts.push(kind.to_owned());
    }
    let header = if parts.is_empty() {
        "remote recognition service returned an error".to_owned()
    } else {
        format!("remote recognition service error ({})", parts.join(", "))
    };
    let mut out = match message.map(str::trim).filter(|m| !m.is_empty()) {
        Some(msg) => format!("{header}: {msg}"),
        None => header,
    };
    if let Some(id) = correlation_id.map(str::trim).filter(|id| !id.is_empty()) {
        out.push_str(&format!(" [{correlation_label}={id}]"));
    }
    out
}

/// Trims leading whitespace from the first item and trailing whitespace from the last,
/// dropping boundary items that become empty while preserving internal whitespace.
pub(crate) fn trim_outer_whitespace<T>(
    items: &mut Vec<T>,
    mut text_mut: impl FnMut(&mut T) -> &mut String,
) {
    while let Some(first) = items.first_mut() {
        let text = text_mut(first);
        let trimmed = text.trim_start();
        if trimmed.is_empty() {
            items.remove(0);
        } else {
            if trimmed.len() != text.len() {
                *text = trimmed.to_owned();
            }
            break;
        }
    }
    while let Some(last) = items.last_mut() {
        let text = text_mut(last);
        let trimmed = text.trim_end();
        if trimmed.is_empty() {
            items.pop();
        } else {
            if trimmed.len() != text.len() {
                *text = trimmed.to_owned();
            }
            break;
        }
    }
}
