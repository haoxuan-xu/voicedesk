use std::sync::Arc;
use std::time::Instant;

use dictation_api::Clock;
use dictation_types::{InsertMethod, ModeOutput};

use crate::{DictationOutcome, DictationRequest};

#[derive(Debug, Clone, Copy)]
struct LastInsertion {
    last_char: char,
    at_ms: u64,
}

/// Remembers the trailing character and monotonic timestamp of the latest successful cursor
/// insertion so consecutive spaced-script dictations within the configured window can prepend a
/// separating space.
pub(crate) struct ContinuationState {
    clock: Option<Arc<dyn Clock>>,
    started_at: Instant,
    last: Option<LastInsertion>,
}

impl ContinuationState {
    pub(crate) fn new() -> Self {
        Self {
            clock: None,
            started_at: Instant::now(),
            last: None,
        }
    }

    pub(crate) fn set_clock(&mut self, clock: Arc<dyn Clock>) {
        self.clock = Some(clock);
    }

    /// Trailing character from the previous cursor insertion when `request` inserts at the cursor
    /// and starts within its configured spacing window.
    pub(crate) fn preceding_char(&self, request: &DictationRequest) -> Option<char> {
        let window_ms = request.continuation.space_window_ms;
        if window_ms == 0 || request.insert_method == InsertMethod::CopyOnly {
            return None;
        }
        if request
            .mode
            .as_ref()
            .is_some_and(|entry| entry.mode.output == ModeOutput::DisplayOnly)
        {
            return None;
        }
        let last = self.last?;
        let elapsed = self.now_ms().saturating_sub(last.at_ms);
        (elapsed <= window_ms).then_some(last.last_char)
    }

    /// Records the trailing character and timestamp when `outcome` placed non-empty text directly
    /// at the cursor. Failed, cancelled, clipboard-only, clipboard-fallback, and display-only
    /// outcomes leave the prior state untouched.
    pub(crate) fn record_outcome(&mut self, outcome: &DictationOutcome) {
        let Some(insert) = &outcome.insert else {
            return;
        };
        if insert.fallback_to_clipboard || insert.method_used == InsertMethod::CopyOnly {
            return;
        }
        let Some(final_text) = outcome.transcript.final_text.as_deref() else {
            return;
        };
        self.record_inserted_text(final_text);
    }

    fn record_inserted_text(&mut self, text: &str) {
        if let Some(last_char) = text::last_insertion_char(text) {
            self.last = Some(LastInsertion {
                last_char,
                at_ms: self.now_ms(),
            });
        }
    }

    fn now_ms(&self) -> u64 {
        match &self.clock {
            Some(clock) => clock.monotonic_ms(),
            None => u64::try_from(self.started_at.elapsed().as_millis()).unwrap_or(u64::MAX),
        }
    }
}

#[cfg(test)]
mod tests {
    use dictation_api::fakes::FakeClock;
    use dictation_types::{AsrOptions, AudioCaptureConfig, InsertMethod, Languages, OutputTiming};

    use super::*;
    use crate::{ContinuationTuning, PartialTuning, PipelineConfig};

    fn sample_request(space_window_ms: u64) -> DictationRequest {
        DictationRequest {
            capture: AudioCaptureConfig::new(1, 1),
            recognition: AsrOptions::new(Languages::parse("en").unwrap()),
            insert_method: InsertMethod::PasteWithClipboardRestore,
            output: OutputTiming::AtTheEnd,
            pause_check_ms: 1,
            partial: PartialTuning {
                min_interval_ms: 0,
                poll_interval_ms: 1,
                ahead_interval_ms: 0,
            },
            continuation: ContinuationTuning { space_window_ms },
            fillers: None,
            chinese_script: None,
            terms: Vec::new(),
            correction: None,
            mode: None,
            keep_audio: false,
        }
    }

    #[test]
    fn previous_insertion_ending_in_space_suppresses_leading_space() {
        let window_ms = PipelineConfig::bundled()
            .unwrap()
            .continuation
            .space_window_ms;
        let clock = FakeClock::new(0);
        let mut state = ContinuationState::new();
        state.set_clock(Arc::new(clock));
        state.record_inserted_text("Hello ");

        let preceding = state.preceding_char(&sample_request(window_ms));
        assert_eq!(preceding, Some(' '));
        assert!(!text::needs_leading_space(preceding.unwrap(), "world"));
    }

    #[test]
    fn elapsed_time_beyond_window_clears_preceding_char() {
        let window_ms = PipelineConfig::bundled()
            .unwrap()
            .continuation
            .space_window_ms;
        let clock = FakeClock::new(0);
        let mut state = ContinuationState::new();
        state.set_clock(Arc::new(clock.clone()));
        state.record_inserted_text("Hello.");

        clock.advance_ms(window_ms);
        assert_eq!(state.preceding_char(&sample_request(window_ms)), Some('.'));

        clock.advance_ms(1);
        assert_eq!(state.preceding_char(&sample_request(window_ms)), None);
    }
}
