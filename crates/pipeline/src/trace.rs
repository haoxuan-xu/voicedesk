use std::time::Instant;

use dictation_types::{ErrorKind, RequestRoute, StageTimings, Transcript};

/// Accumulated engine route, fallback, and timing metadata across one dictation.
#[derive(Default)]
pub(crate) struct RecognizedTrace {
    pub(crate) timings: StageTimings,
    pub(crate) request_routes: Vec<RequestRoute>,
    pub(crate) used_fallback: bool,
    pub(crate) primary_failure_kind: Option<ErrorKind>,
}

impl RecognizedTrace {
    pub(crate) fn from_transcript(transcript: &Transcript, fallback_asr_ms: Option<u64>) -> Self {
        let mut trace = Self::default();
        trace.merge_transcript(transcript, fallback_asr_ms);
        trace
    }

    pub(crate) fn merge_transcript(
        &mut self,
        transcript: &Transcript,
        fallback_asr_ms: Option<u64>,
    ) {
        let mut saw_asr_timing = false;
        for timing in &transcript.timings.stages {
            if timing.stage == "asr" {
                saw_asr_timing = true;
            }
            self.timings.record(&timing.stage, timing.ms);
        }
        if !saw_asr_timing && let Some(ms) = fallback_asr_ms {
            self.timings.record("asr", ms);
        }
        for route in &transcript.request_routes {
            if !self.request_routes.contains(route) {
                self.request_routes.push(route.clone());
            }
        }
        if transcript.used_fallback {
            self.used_fallback = true;
        }
        if self.primary_failure_kind.is_none()
            && let Some(kind) = &transcript.primary_failure_kind
        {
            self.primary_failure_kind = Some(kind.clone());
        }
    }

    pub(crate) fn merge(&mut self, other: Self) {
        self.merge_timings(&other);
        for route in other.request_routes {
            if !self.request_routes.contains(&route) {
                self.request_routes.push(route);
            }
        }
        if other.used_fallback {
            self.used_fallback = true;
        }
        if self.primary_failure_kind.is_none() {
            self.primary_failure_kind = other.primary_failure_kind;
        }
    }

    /// Accumulates elapsed stage timings from a superseded or discarded speculative preview so
    /// costs such as cold model loading are never dropped when a later preview replaces it.
    pub(crate) fn merge_timings(&mut self, other: &Self) {
        for timing in &other.timings.stages {
            self.timings.record(&timing.stage, timing.ms);
        }
    }

    pub(crate) fn apply_to(
        &self,
        transcript: &mut Transcript,
        clean_ms: u64,
        llm_ms: Option<u64>,
        insert_ms: Option<u64>,
        total_ms: u64,
    ) {
        transcript.timings = self.timings.clone();
        transcript.timings.record("clean", clean_ms);
        if let Some(ms) = llm_ms {
            transcript.timings.record("llm", ms);
        }
        if let Some(ms) = insert_ms {
            transcript.timings.record("insert", ms);
        }
        transcript.timings.total_ms = Some(total_ms);
        transcript.request_routes = self.request_routes.clone();
        transcript.used_fallback = self.used_fallback;
        transcript.primary_failure_kind = self.primary_failure_kind.clone();
    }
}

pub(crate) fn elapsed_ms(started: Instant) -> u64 {
    u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX)
}
