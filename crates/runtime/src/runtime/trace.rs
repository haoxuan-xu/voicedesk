use dictation_types::{
    AppError, HistoryEntry, InsertOutcome, RequestRoute, SkippedFallback, StageTimings, Transcript,
};
use pipeline::DictationOutcome;

use crate::asr_fallback::{STAGE_ASR, STAGE_ASR_SKIPPED};

const DICTATION_MODE: &str = "dictation";

/// Runtime provenance extracted from an actual dictation run for history persistence and logs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DictationTrace {
    pub(super) engine: Option<String>,
    pub(super) model: Option<String>,
    pub(super) used_fallback: bool,
    pub(super) primary_failure_kind: Option<String>,
    pub(super) skipped_fallbacks: Vec<SkippedFallback>,
    pub(super) insert_method: String,
}

impl DictationTrace {
    pub(super) fn from_completed(outcome: &DictationOutcome) -> Self {
        let has_text = !outcome.transcript.effective_text().is_empty();
        let insert_method =
            delivery_method_label(outcome.insert.as_ref(), true, has_text).to_owned();
        Self::from_transcript(&outcome.transcript, insert_method)
    }

    pub(super) fn from_failed(transcript: &Transcript) -> Self {
        Self::from_transcript(transcript, "failed".to_owned())
    }

    fn from_transcript(transcript: &Transcript, insert_method: String) -> Self {
        let (engine, model) = extract_engine_and_model(&transcript.request_routes);
        let primary_failure_kind = transcript
            .used_fallback
            .then(|| {
                transcript
                    .primary_failure_kind
                    .as_ref()
                    .map(|kind| kind.code().into_owned())
            })
            .flatten();
        let skipped_fallbacks = extract_skipped_fallbacks(&transcript.request_routes);
        Self {
            engine,
            model,
            used_fallback: transcript.used_fallback,
            primary_failure_kind,
            skipped_fallbacks,
            insert_method,
        }
    }

    pub(super) fn apply_to(&self, mut entry: HistoryEntry) -> HistoryEntry {
        if let Some(engine) = &self.engine {
            entry = entry.with_engine(engine.clone());
        }
        if let Some(model) = &self.model {
            entry = entry.with_model(model.clone());
        }
        entry = entry
            .with_used_fallback(self.used_fallback)
            .with_skipped_fallbacks(self.skipped_fallbacks.clone())
            .with_insert_method(self.insert_method.clone());
        if let Some(kind) = &self.primary_failure_kind {
            entry = entry.with_primary_failure_kind(kind.clone());
        }
        entry
    }

    pub(super) fn summary_line(
        &self,
        at_ms: u64,
        mode: Option<&str>,
        timings: &StageTimings,
    ) -> String {
        format!(
            "at_ms={at_ms} mode={} engine={} model={} fallback={} primary_failure={} skipped={} insert={} timings={}",
            mode.unwrap_or(DICTATION_MODE),
            self.engine.as_deref().unwrap_or("none"),
            self.model.as_deref().unwrap_or("none"),
            self.used_fallback,
            self.primary_failure_kind.as_deref().unwrap_or("none"),
            format_skipped_fallbacks(&self.skipped_fallbacks),
            self.insert_method,
            format_stage_timings(timings),
        )
    }

    pub(super) fn log_completed(&self, at_ms: u64, mode: Option<&str>, timings: &StageTimings) {
        log::info!(
            target: "voicedeck::dictation",
            "dictation completed {}",
            self.summary_line(at_ms, mode, timings)
        );
    }

    pub(super) fn log_failed(
        &self,
        at_ms: u64,
        mode: Option<&str>,
        timings: &StageTimings,
        error: &AppError,
    ) {
        log::error!(
            target: "voicedeck::dictation",
            "dictation failed {} error_kind={} error={}",
            self.summary_line(at_ms, mode, timings),
            error.kind.code(),
            error
        );
    }
}

/// Extracts the effective recognition engine and model from the winning route.
pub(super) fn extract_engine_and_model(
    routes: &[RequestRoute],
) -> (Option<String>, Option<String>) {
    let Some(route) = routes
        .iter()
        .rev()
        .find(|route| route.stage == STAGE_ASR)
        .or_else(|| routes.last())
    else {
        return (None, None);
    };

    let provider = route.provider_id.as_str();
    let model_id = route.model_id.as_ref().map(|id| id.as_str());
    match model_id {
        Some(model) => {
            let suffix = format!("/{model}");
            let engine = provider
                .strip_suffix(&suffix)
                .filter(|head| !head.is_empty())
                .unwrap_or(provider);
            (Some(engine.to_owned()), Some(model.to_owned()))
        }
        None => match provider.split_once('/') {
            Some((engine, model)) if !engine.is_empty() && !model.is_empty() => {
                (Some(engine.to_owned()), Some(model.to_owned()))
            }
            _ => (Some(provider.to_owned()), None),
        },
    }
}

pub(super) fn delivery_method_label(
    insert: Option<&InsertOutcome>,
    inserted: bool,
    has_text: bool,
) -> &'static str {
    match insert {
        Some(outcome) if outcome.fallback_to_clipboard => "clipboard-fallback",
        Some(outcome) => outcome.method_used.as_str(),
        None if !inserted => "failed",
        None if has_text => "display-only",
        None => "none",
    }
}

/// Formats stage timings as compact key=value millisecond pairs for structured summary logs.
pub(super) fn format_stage_timings(timings: &StageTimings) -> String {
    let mut parts: Vec<String> = timings
        .stages
        .iter()
        .map(|timing| format!("{}={}ms", timing.stage, timing.ms))
        .collect();
    if let Some(total_ms) = timings.total_ms {
        parts.push(format!("total={total_ms}ms"));
    }
    if parts.is_empty() {
        "none".to_owned()
    } else {
        parts.join(",")
    }
}

fn extract_skipped_fallbacks(routes: &[RequestRoute]) -> Vec<SkippedFallback> {
    routes
        .iter()
        .filter(|route| route.stage == STAGE_ASR_SKIPPED)
        .map(|route| SkippedFallback {
            engine: route.provider_id.as_str().to_owned(),
            reason: route
                .reason
                .as_deref()
                .map(single_line)
                .filter(|reason| !reason.is_empty())
                .unwrap_or_else(|| "unknown".to_owned()),
        })
        .collect()
}

fn format_skipped_fallbacks(skipped: &[SkippedFallback]) -> String {
    if skipped.is_empty() {
        return "none".to_owned();
    }
    skipped
        .iter()
        .map(|item| format!("{}({})", item.engine, single_line(&item.reason)))
        .collect::<Vec<_>>()
        .join(";")
}

fn single_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}
