use std::borrow::Cow;
use std::time::Instant;

use dictation_types::{
    AppResult, ErrorKind, InsertMethod, InsertOutcome, OutputTiming, PasteRead, TranscriptSegment,
};

use super::{Inserting, Worker};
use crate::PipelineEvent;
use crate::clean::{clean_segments, following};
use crate::live::LiveStep;
use crate::trace::elapsed_ms;

impl Worker {
    fn inserts_while_speaking(&self) -> bool {
        matches!(
            self.output,
            OutputTiming::WhileSpeaking | OutputTiming::Live
        )
    }

    pub(super) fn sync_output(&mut self, commit_segments: bool, force_emit: bool) {
        if self.cancel.is_cancelled() {
            return;
        }
        let live_active = self.recognized.live.is_active();
        if self.listener.is_some() || live_active {
            let (stable, pending) = self.current_partial();
            let stable_changed = stable != self.last_stable;
            let pending_changed = pending != self.last_pending;
            let should_emit = if stable_changed || force_emit {
                true
            } else if pending_changed {
                let now = Instant::now();
                let throttled = !self.partial_min_interval.is_zero()
                    && self.last_partial_sent.is_some_and(|at| {
                        now.saturating_duration_since(at) < self.partial_min_interval
                    });
                if throttled {
                    self.throttled_pending = true;
                    false
                } else {
                    true
                }
            } else {
                false
            };

            if should_emit && (stable_changed || pending_changed) {
                self.throttled_pending = false;
                self.last_partial_sent = Some(Instant::now());
                self.last_stable.clone_from(&stable);
                self.last_pending.clone_from(&pending);
                if let Some(listener) = &self.listener {
                    listener(&PipelineEvent::Partial {
                        id: self.id.clone(),
                        stable: stable.clone(),
                        pending: pending.clone(),
                    });
                }
                if live_active {
                    let stable_delta = stable.strip_prefix(&self.recognized.inserted).unwrap_or("");
                    let insert_started = Instant::now();
                    match self.recognized.live.update(
                        &*self.inserting.injector,
                        stable_delta,
                        &pending,
                    ) {
                        LiveStep::Updated(outcome) => {
                            self.recognized.insert_ms = self
                                .recognized
                                .insert_ms
                                .saturating_add(elapsed_ms(insert_started));
                            self.recognized.insert_ran = true;
                            self.recognized.insert = Some(outcome);
                            self.recognized.inserted = stable;
                            self.recognized.inserted_segments = self.recognized.segments.len();
                        }
                        LiveStep::Unchanged => {
                            self.recognized.inserted = stable;
                            self.recognized.inserted_segments = self.recognized.segments.len();
                        }
                        LiveStep::FellBack(residual) => {
                            self.recognized.insert_ms = self
                                .recognized
                                .insert_ms
                                .saturating_add(elapsed_ms(insert_started));
                            self.recognized.insert_ran = true;
                            self.recognized.inserted.push_str(&residual);
                        }
                        LiveStep::Inactive => {}
                    }
                }
            } else if !pending_changed {
                self.throttled_pending = false;
            }
        }
        if commit_segments && !self.recognized.live.is_active() && self.inserts_while_speaking() {
            self.insert_while_speaking();
        }
    }

    fn insert_while_speaking(&mut self) {
        if self.recognized.insert_failure.is_some() || self.cancel.is_cancelled() {
            return;
        }
        let stable = text::join_segment_texts(&self.cleaned).trim().to_owned();
        let (joined, next) = match stable.strip_prefix(&self.recognized.inserted) {
            Some(delta) => (stable.clone(), delta.to_owned()),
            None => {
                if self.recognized.inserted_segments >= self.recognized.segments.len() {
                    return;
                }
                let text =
                    text::join_segment_texts(&self.cleaned[self.recognized.inserted_segments..])
                        .trim()
                        .to_owned();
                following(&self.recognized.inserted, &text)
            }
        };
        let leading_space = self.recognized.inserted.is_empty()
            && self
                .preceding_char
                .is_some_and(|prev| text::needs_leading_space(prev, &next));
        let inserted = next.is_empty() || {
            let insert_started = Instant::now();
            self.recognized.insert_ran = true;
            let result = insert(&self.inserting, &next, leading_space);
            self.recognized.insert_ms = self
                .recognized
                .insert_ms
                .saturating_add(elapsed_ms(insert_started));
            match result {
                Ok(outcome) => {
                    self.recognized.insert = Some(outcome);
                    true
                }
                Err(error) => {
                    self.recognized.insert_failure = Some(error);
                    false
                }
            }
        };
        if inserted {
            self.recognized.inserted = joined;
            self.recognized.inserted_segments = self.recognized.segments.len();
        }
    }

    fn current_partial(&self) -> (String, String) {
        let stable = text::join_segment_texts(&self.cleaned).trim().to_owned();
        let tentative_source: Option<&[TranscriptSegment]> = self
            .stream
            .as_ref()
            .filter(|stream| !stream.pending_segments.is_empty())
            .map(|stream| stream.pending_segments.as_slice())
            .or_else(|| {
                self.ahead
                    .as_ref()
                    .filter(|ahead| !ahead.segments.is_empty())
                    .map(|ahead| ahead.segments.as_slice())
            });
        let pending = match tentative_source {
            Some(tentative) => {
                let pending_cleaned = clean_segments(
                    tentative,
                    &self.recognition,
                    self.fillers.as_ref(),
                    self.chinese_script,
                    &self.terms,
                );
                let mut combined = Vec::with_capacity(self.cleaned.len() + pending_cleaned.len());
                combined.extend_from_slice(&self.cleaned);
                combined.extend(pending_cleaned);
                let full = text::join_segment_texts(&combined).trim().to_owned();
                full.strip_prefix(&stable)
                    .map(str::to_owned)
                    .unwrap_or_default()
            }
            None => String::new(),
        };
        (stable, pending)
    }
}

/// Inserts `text` (with a leading space when `leading_space` is set for a cursor insertion), or
/// copies the unprefixed `text` to the clipboard when inserting fails or a paste was taken by
/// nothing.
pub(crate) fn insert(
    inserting: &Inserting,
    text: &str,
    leading_space: bool,
) -> AppResult<InsertOutcome> {
    let injector = &inserting.injector;
    let payload: Cow<'_, str> = if leading_space && inserting.method != InsertMethod::CopyOnly {
        Cow::Owned(format!(" {text}"))
    } else {
        Cow::Borrowed(text)
    };
    let why = match injector.insert(&payload, inserting.method) {
        Ok(outcome) if outcome.paste_read != Some(PasteRead::Unread) => return Ok(outcome),
        Ok(_) => {
            log::warn!(
                target: "pipeline",
                "Pasted text was not read by any application (method={}); falling back to clipboard",
                inserting.method.as_str()
            );
            "nothing took the pasted text".to_owned()
        }
        Err(error) if inserting.method == InsertMethod::CopyOnly => {
            log::error!(
                target: "pipeline",
                "Clipboard copy failed (method={}, kind={}): {error}",
                inserting.method.as_str(),
                error.kind.code()
            );
            return Err(error);
        }
        Err(error) if matches!(error.kind, ErrorKind::PermissionDenied(_)) => {
            log::error!(
                target: "pipeline",
                "Text insertion denied (method={}, kind={}): {error}",
                inserting.method.as_str(),
                error.kind.code()
            );
            let _ =
                injector.copy_fallback(text, &error.message, injector.check_injection_warning());
            return Err(error);
        }
        Err(error) => {
            log::warn!(
                target: "pipeline",
                "Text insertion failed (method={}, kind={}); falling back to clipboard: {error}",
                inserting.method.as_str(),
                error.kind.code()
            );
            error.message
        }
    };
    injector
        .copy_fallback(text, &why, injector.check_injection_warning())
        .inspect_err(|error| {
            log::error!(
                target: "pipeline",
                "Clipboard fallback after insertion failure also failed (method={}, kind={}): {error}",
                inserting.method.as_str(),
                error.kind.code()
            );
        })
}
