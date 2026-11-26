use std::time::Instant;

use dictation_api::AsrSession;
use dictation_types::{AppError, AppResult, AudioChunk, Transcript, TranscriptSegment};

use super::Worker;
use crate::clean::clean_segments;
use crate::trace::{RecognizedTrace, elapsed_ms};

pub(super) struct ActiveStream {
    pub(super) session: Box<dyn AsrSession>,
    /// Length of `recognized.segments` / `cleaned` before this session opened, so finalised
    /// segments from this session replace only its own tail.
    pub(super) base_segments: usize,
    pub(super) samples_pushed: usize,
    pub(super) pending_segments: Vec<TranscriptSegment>,
    pub(super) started_at: Instant,
    /// Latest trace seen in partials, retained if the session fails before finishing.
    pub(super) last_partial_trace: Option<RecognizedTrace>,
}

impl Worker {
    pub(super) fn has_active_stream(&self) -> bool {
        self.stream.is_some() && self.recognized.failure.is_none() && !self.cancel.is_cancelled()
    }

    fn open_stream(&mut self) -> AppResult<()> {
        let mut opts = self.recognition.clone();
        opts.streaming = true;
        let started_at = Instant::now();
        let session = self.engine.start(opts)?;
        self.stream = Some(ActiveStream {
            session,
            base_segments: self.recognized.segments.len(),
            samples_pushed: 0,
            pending_segments: Vec::new(),
            started_at,
            last_partial_trace: None,
        });
        Ok(())
    }

    pub(super) fn push_stream_audio(&mut self, mut remaining: &[f32]) -> AppResult<()> {
        while !remaining.is_empty() {
            if self.stream.is_none() {
                self.open_stream()?;
            }
            let take = match self.max_session_samples {
                Some(limit) if limit > 0 => {
                    let pushed = self.stream.as_ref().map_or(0, |s| s.samples_pushed);
                    let room = limit.saturating_sub(pushed);
                    if room == 0 {
                        self.finish_active_stream()?;
                        continue;
                    }
                    remaining.len().min(room)
                }
                _ => remaining.len(),
            };
            let slice = &remaining[..take];
            let partial = match self.stream.as_mut() {
                Some(stream) => {
                    let partial = stream.session.push_audio(slice)?;
                    stream.samples_pushed = stream.samples_pushed.saturating_add(slice.len());
                    partial
                }
                None => None,
            };
            if let Some(transcript) = partial {
                self.apply_stream_partial(transcript);
            } else if self.throttled_pending {
                self.sync_output(false, false);
            }
            remaining = &remaining[take..];
            if let Some(limit) = self.max_session_samples
                && limit > 0
                && !remaining.is_empty()
                && self
                    .stream
                    .as_ref()
                    .is_some_and(|s| s.samples_pushed >= limit)
            {
                self.finish_active_stream()?;
            }
        }
        Ok(())
    }

    pub(super) fn poll_stream(&mut self) {
        let outcome = match self.stream.as_mut() {
            Some(stream) => stream.session.push_audio(&[]),
            None => return,
        };
        match outcome {
            Ok(Some(transcript)) => self.apply_stream_partial(transcript),
            Ok(None) => {
                if self.throttled_pending {
                    self.sync_output(false, false);
                }
            }
            Err(error) => {
                self.fail_stream(error);
            }
        }
    }

    pub(super) fn finish_stream_rest(&mut self, rest: AudioChunk) -> AppResult<()> {
        if !rest.samples.is_empty() {
            self.push_stream_audio(&rest.samples)?;
        }
        if self.stream.is_some() {
            self.finish_active_stream()?;
        }
        Ok(())
    }

    pub(super) fn cancel_stream(&mut self) {
        if let Some(mut stream) = self.stream.take() {
            let _ = stream.session.cancel();
        }
    }

    /// Closes a failed streaming session while promoting any tentative text already recognised by
    /// the session so the user does not lose words spoken before the failure.
    pub(super) fn fail_stream(&mut self, error: AppError) {
        if let Some(mut stream) = self.stream.take() {
            let pending = std::mem::take(&mut stream.pending_segments);
            let _ = stream.session.cancel();
            if let Some(trace) = stream.last_partial_trace.take() {
                self.recognized.trace.merge(trace);
            }
            if !self.cancel.is_cancelled() && !error.is_cancelled() && !pending.is_empty() {
                let finalised = pending
                    .into_iter()
                    .map(|seg| seg.with_final(true))
                    .collect();
                self.add(finalised);
            }
        }
        self.record_failure(error);
    }

    fn apply_stream_partial(&mut self, transcript: Transcript) {
        let Some((base, started_at)) = self
            .stream
            .as_ref()
            .map(|s| (s.base_segments, s.started_at))
        else {
            return;
        };
        let partial_trace =
            RecognizedTrace::from_transcript(&transcript, Some(elapsed_ms(started_at)));
        let (finals, mut tentatives) = split_stream_segments(transcript, true);
        let stable_grew = match self.update_stream_finals(base, finals) {
            FinalsUpdate::Accepted { grew } => grew,
            FinalsUpdate::Rejected {
                finals,
                finals_cleaned,
            } => {
                let mut tail = self.extract_rejected_tail(base, finals, &finals_cleaned);
                for seg in &mut tail {
                    seg.is_final = false;
                }
                tail.append(&mut tentatives);
                tentatives = tail;
                false
            }
        };
        if let Some(stream) = self.stream.as_mut() {
            stream.pending_segments = tentatives;
            stream.last_partial_trace = Some(partial_trace);
        }
        self.sync_output(stable_grew, false);
    }

    fn finish_active_stream(&mut self) -> AppResult<()> {
        let Some(mut stream) = self.stream.take() else {
            return Ok(());
        };
        let transcript = match stream.session.finish() {
            Ok(transcript) => transcript,
            Err(error) => {
                if let Some(trace) = stream.last_partial_trace.take() {
                    self.recognized.trace.merge(trace);
                }
                if !self.cancel.is_cancelled()
                    && !error.is_cancelled()
                    && !stream.pending_segments.is_empty()
                {
                    let finalised = stream
                        .pending_segments
                        .into_iter()
                        .map(|seg| seg.with_final(true))
                        .collect();
                    self.add(finalised);
                }
                return Err(error);
            }
        };
        self.recognized
            .trace
            .merge_transcript(&transcript, Some(elapsed_ms(stream.started_at)));
        let (finals, _) = split_stream_segments(transcript, false);
        if let FinalsUpdate::Rejected {
            finals,
            finals_cleaned,
        } = self.update_stream_finals(stream.base_segments, finals)
        {
            let mut tail =
                self.extract_rejected_tail(stream.base_segments, finals, &finals_cleaned);
            if tail.is_empty() && !stream.pending_segments.is_empty() {
                tail = stream
                    .pending_segments
                    .into_iter()
                    .map(|seg| seg.with_final(true))
                    .collect();
            }
            if !tail.is_empty() {
                let tail_cleaned = clean_segments(
                    &tail,
                    &self.recognition,
                    self.fillers.as_ref(),
                    self.chinese_script,
                    &self.terms,
                );
                self.recognized.segments.extend(tail);
                self.cleaned.extend(tail_cleaned);
            }
        }
        self.sync_output(true, true);
        Ok(())
    }

    /// Replaces this streaming session's committed slice only when doing so keeps `stable`
    /// monotonic (never shrinking or rewriting an earlier committed or inserted prefix).
    fn update_stream_finals(
        &mut self,
        base: usize,
        finals: Vec<TranscriptSegment>,
    ) -> FinalsUpdate {
        let finals_cleaned = clean_segments(
            &finals,
            &self.recognition,
            self.fillers.as_ref(),
            self.chinese_script,
            &self.terms,
        );
        let mut candidate_cleaned = Vec::with_capacity(base + finals_cleaned.len());
        candidate_cleaned.extend_from_slice(&self.cleaned[..base]);
        candidate_cleaned.extend_from_slice(&finals_cleaned);
        let candidate_stable = text::join_segment_texts(&candidate_cleaned)
            .trim()
            .to_owned();
        if !candidate_stable.starts_with(&self.last_stable)
            || !candidate_stable.starts_with(&self.recognized.inserted)
        {
            return FinalsUpdate::Rejected {
                finals,
                finals_cleaned,
            };
        }
        self.recognized.segments.truncate(base);
        self.recognized.segments.extend(finals);
        self.cleaned.truncate(base);
        self.cleaned.extend(finals_cleaned);
        FinalsUpdate::Accepted {
            grew: candidate_stable != self.last_stable,
        }
    }

    /// Extracts only the trailing speech that follows this session's already-committed text when
    /// a final/partial transcript rewrote an earlier committed prefix.
    fn extract_rejected_tail(
        &self,
        base: usize,
        finals: Vec<TranscriptSegment>,
        finals_cleaned: &[TranscriptSegment],
    ) -> Vec<TranscriptSegment> {
        let committed_in_session = self.cleaned.len().saturating_sub(base);
        let session_committed = text::join_segment_texts(&self.cleaned[base..])
            .trim()
            .to_owned();
        let finals_text = text::join_segment_texts(finals_cleaned).trim().to_owned();
        if finals_text.is_empty() {
            return Vec::new();
        }
        if session_committed.is_empty() {
            return finals;
        }

        if committed_in_session > 0 && finals.len() > committed_in_session {
            let prefix_text = text::join_segment_texts(&finals_cleaned[..committed_in_session])
                .trim()
                .to_owned();
            let tail_cleaned_text =
                text::join_segment_texts(&finals_cleaned[committed_in_session..])
                    .trim()
                    .to_owned();
            if !tail_cleaned_text.is_empty()
                && char_edit_distance(&session_committed, &prefix_text)
                    <= char_edit_distance(&session_committed, &finals_text)
            {
                return finals.into_iter().skip(committed_in_session).collect();
            }
        }

        let Some(tail_text) = tail_after_aligned_prefix(&session_committed, &finals_text) else {
            return Vec::new();
        };
        let template = finals.last();
        vec![TranscriptSegment {
            text: tail_text.to_owned(),
            start_ms: template.map_or(0, |s| s.start_ms),
            end_ms: template.map_or(0, |s| s.end_ms),
            language: template.and_then(|s| s.language.clone()),
            confidence: template.and_then(|s| s.confidence),
            is_final: true,
        }]
    }
}

enum FinalsUpdate {
    Accepted {
        grew: bool,
    },
    Rejected {
        finals: Vec<TranscriptSegment>,
        finals_cleaned: Vec<TranscriptSegment>,
    },
}

fn prefix_edit_distances(committed: &[char], candidate: &[char]) -> Vec<usize> {
    let mut prev: Vec<usize> = (0..=candidate.len()).collect();
    let mut curr = vec![0usize; candidate.len() + 1];
    for (i, &cc) in committed.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &fc) in candidate.iter().enumerate() {
            let cost = usize::from(!cc.to_lowercase().eq(fc.to_lowercase()));
            let delete = prev[j + 1] + 1;
            let insert = curr[j] + 1;
            let substitute = prev[j] + cost;
            curr[j + 1] = delete.min(insert).min(substitute);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev
}

fn char_edit_distance(a: &str, b: &str) -> usize {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    prefix_edit_distances(&a_chars, &b_chars)[b_chars.len()]
}

/// Finds the valid word/script boundary in `candidate` whose prefix best aligns with `committed`,
/// returning the trimmed remainder after that boundary when non-empty.
fn tail_after_aligned_prefix<'a>(committed: &str, candidate: &'a str) -> Option<&'a str> {
    let c_chars: Vec<char> = committed.chars().collect();
    let f_chars: Vec<char> = candidate.chars().collect();
    if c_chars.is_empty() || f_chars.is_empty() {
        return None;
    }
    let distances = prefix_edit_distances(&c_chars, &f_chars);
    let mut best_j = 0usize;
    let mut best_dist = usize::MAX;
    for (j, &dist) in distances.iter().enumerate() {
        if !can_split_at(&f_chars, j) {
            continue;
        }
        if dist <= best_dist {
            best_dist = dist;
            best_j = j;
        }
    }
    if best_j == 0 || best_j >= f_chars.len() {
        return None;
    }
    let byte_offset = candidate
        .char_indices()
        .nth(best_j)
        .map_or(candidate.len(), |(idx, _)| idx);
    let tail = candidate[byte_offset..].trim();
    (!tail.is_empty()).then_some(tail)
}

fn can_split_at(chars: &[char], index: usize) -> bool {
    if index == 0 || index >= chars.len() {
        return true;
    }
    let left = chars[index - 1];
    let right = chars[index];
    if !(left.is_alphanumeric() && right.is_alphanumeric()) {
        return true;
    }
    let left_str = left.to_string();
    let right_str = right.to_string();
    let joined = text::join_segment_texts(&[plain_segment(&left_str), plain_segment(&right_str)]);
    joined.len() == left_str.len() + right_str.len()
}

fn plain_segment(text: &str) -> TranscriptSegment {
    TranscriptSegment {
        text: text.to_owned(),
        start_ms: 0,
        end_ms: 0,
        language: None,
        confidence: None,
        is_final: true,
    }
}

fn split_stream_segments(
    transcript: Transcript,
    is_partial: bool,
) -> (Vec<TranscriptSegment>, Vec<TranscriptSegment>) {
    if transcript.segments.is_empty() {
        let trimmed = transcript.raw_text.trim();
        if trimmed.is_empty() {
            return (Vec::new(), Vec::new());
        }
        let seg = TranscriptSegment {
            text: trimmed.to_owned(),
            start_ms: 0,
            end_ms: transcript.audio_duration_ms,
            language: None,
            confidence: None,
            is_final: !is_partial,
        };
        return if is_partial {
            (Vec::new(), vec![seg])
        } else {
            (vec![seg], Vec::new())
        };
    }

    if !is_partial {
        let finals = transcript
            .segments
            .into_iter()
            .map(|seg| seg.with_final(true))
            .collect();
        return (finals, Vec::new());
    }

    let mut finals = Vec::new();
    let mut tentatives = Vec::new();
    for seg in transcript.segments {
        if seg.is_final {
            finals.push(seg);
        } else {
            tentatives.push(seg);
        }
    }
    (finals, tentatives)
}
