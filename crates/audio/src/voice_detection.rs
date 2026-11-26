use std::fmt;

use dictation_types::{AppError, AppResult, AudioChunk};

use crate::measure::{loudness, ms_to_frames};
use crate::speech_span::SpeechSpan;
use crate::{ResampleTuning, resample_to_mono};

/// Says how likely a short frame is to be speech, at the format it declares.
pub trait FrameScorer: Send {
    fn sample_rate_hz(&self) -> u32;

    fn frame_len(&self) -> usize;

    /// From 0 to 1 for a frame of samples within full scale. Frames arrive in order, so a
    /// scorer may carry state between them.
    fn score(&mut self, frame: &[f32]) -> AppResult<f32>;

    fn reset(&mut self);
}

#[derive(Debug, Clone, PartialEq)]
pub struct VoiceDetectionConfig {
    pub speech_threshold: f32,
    /// Not above `speech_threshold`.
    pub silence_threshold: f32,
    /// Root mean square, 0 to 1; quieter frames are never speech.
    pub min_loudness: f32,
    pub min_speech_ms: u32,
    pub min_silence_ms: u32,
    pub pad_ms: u32,
}

impl VoiceDetectionConfig {
    pub fn validate(&self) -> AppResult<()> {
        let in_unit = |value: f32| (0.0..=1.0).contains(&value);
        if !(self.speech_threshold > 0.0 && self.speech_threshold <= 1.0) {
            return Err(AppError::validation(
                "speech_threshold must be above 0, or every sound counts as speech, and at most 1",
            ));
        }
        if !in_unit(self.silence_threshold) || self.silence_threshold > self.speech_threshold {
            return Err(AppError::validation(
                "silence_threshold must be between 0 and speech_threshold",
            ));
        }
        if !in_unit(self.min_loudness) {
            return Err(AppError::validation("min_loudness must be between 0 and 1"));
        }
        Ok(())
    }
}

struct ScoreCache {
    /// Whole-frame mono samples already scored in `scorer`.
    scored_samples: usize,
    /// First and last scored whole frames used to verify prefix continuity across appends.
    first_frame: Vec<f32>,
    last_frame: Vec<f32>,
    scores: Vec<Option<f32>>,
}

pub struct VoiceDetector<S: FrameScorer> {
    config: VoiceDetectionConfig,
    resampling: ResampleTuning,
    scorer: S,
    cache: Option<ScoreCache>,
}

impl<S: FrameScorer> fmt::Debug for VoiceDetector<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VoiceDetector")
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

impl<S: FrameScorer> VoiceDetector<S> {
    pub fn new(
        config: VoiceDetectionConfig,
        scorer: S,
        resampling: ResampleTuning,
    ) -> AppResult<Self> {
        config.validate()?;
        resampling.validate()?;
        if scorer.frame_len() == 0 || scorer.sample_rate_hz() == 0 {
            return Err(AppError::validation(
                "a frame scorer must declare a frame length and a sample rate",
            ));
        }
        Ok(Self {
            config,
            resampling,
            scorer,
            cache: None,
        })
    }

    /// `samples` must be mono at the scorer's rate and within full scale, as resampling leaves
    /// them. Frames are scored at their original level so ambient noise is never boosted into
    /// speech loudness; `None` marks a frame below the loudness floor, and a trailing partial
    /// frame is padded with silence.
    fn frame_scores(&mut self, samples: &[f32]) -> AppResult<Vec<Option<f32>>> {
        self.scorer.reset();
        let frame_len = self.scorer.frame_len();
        let mut scores = Vec::with_capacity(samples.len().div_ceil(frame_len));
        let mut frame = vec![0.0f32; frame_len];
        for piece in samples.chunks(frame_len) {
            frame.fill(0.0);
            frame[..piece.len()].copy_from_slice(piece);
            let level = loudness(&frame[..piece.len()]);
            let score = self.scorer.score(&frame)?;
            scores.push((level >= self.config.min_loudness).then_some(score));
        }
        Ok(scores)
    }

    /// Spans are in frames of `chunk`, in order, and do not overlap.
    pub fn detect(&mut self, chunk: &AudioChunk) -> AppResult<Vec<SpeechSpan>> {
        self.cache = None;
        if chunk.channels == 0 {
            return Err(AppError::validation(
                "audio channel count must be greater than zero",
            ));
        }
        let input_frames = chunk.samples.len() / usize::from(chunk.channels);
        if input_frames == 0 {
            return Ok(Vec::new());
        }
        let rate = self.scorer.sample_rate_hz();
        let analysed = resample_to_mono(chunk, rate, &self.resampling)?;
        let total = analysed.samples.len();
        let frame_len = self.scorer.frame_len();
        let scores = self.frame_scores(&analysed.samples)?;
        Ok(spans_from_scores(
            &self.config,
            &scores,
            total,
            frame_len,
            rate,
            chunk.sample_rate_hz,
            input_frames,
        ))
    }

    /// Detects speech incrementally across repeated append-only calls at the scorer's native mono
    /// sample rate, avoiding O(N^2) rescoring of unchanged prefixes during live recording.
    /// Automatically resets whenever the buffer is shortened or its prefix changes, and falls back
    /// to [`Self::detect`] for other sample rates or multi-channel chunks.
    pub fn detect_incremental(&mut self, chunk: &AudioChunk) -> AppResult<Vec<SpeechSpan>> {
        if chunk.channels == 0 {
            return Err(AppError::validation(
                "audio channel count must be greater than zero",
            ));
        }
        let input_frames = chunk.samples.len() / usize::from(chunk.channels);
        if input_frames == 0 {
            self.cache = None;
            return Ok(Vec::new());
        }
        let rate = self.scorer.sample_rate_hz();
        let frame_len = self.scorer.frame_len();
        if chunk.channels != 1 || chunk.sample_rate_hz != rate || chunk.samples.len() < frame_len {
            return self.detect(chunk);
        }

        let whole_len = (chunk.samples.len() / frame_len) * frame_len;
        let samples = &chunk.samples[..whole_len];
        let cache_matches = self.cache.as_ref().is_some_and(|cache| {
            cache.scored_samples >= frame_len
                && cache.scored_samples <= whole_len
                && samples[..frame_len] == cache.first_frame[..]
                && samples[cache.scored_samples - frame_len..cache.scored_samples]
                    == cache.last_frame[..]
        });
        if !cache_matches {
            self.scorer.reset();
            self.cache = Some(ScoreCache {
                scored_samples: 0,
                first_frame: samples[..frame_len].to_vec(),
                last_frame: Vec::new(),
                scores: Vec::with_capacity(whole_len / frame_len),
            });
        }
        let cache = self.cache.as_mut().expect("cache initialized above");
        if whole_len > cache.scored_samples {
            for frame in samples[cache.scored_samples..].chunks_exact(frame_len) {
                let level = loudness(frame);
                let score = self.scorer.score(frame)?;
                cache
                    .scores
                    .push((level >= self.config.min_loudness).then_some(score));
            }
            cache.scored_samples = whole_len;
            cache.last_frame.clear();
            cache
                .last_frame
                .extend_from_slice(&samples[whole_len - frame_len..whole_len]);
        }
        Ok(spans_from_scores(
            &self.config,
            &cache.scores,
            whole_len,
            frame_len,
            rate,
            chunk.sample_rate_hz,
            input_frames,
        ))
    }
}

fn spans_from_scores(
    config: &VoiceDetectionConfig,
    scores: &[Option<f32>],
    total: usize,
    frame_len: usize,
    scorer_rate: u32,
    input_rate: u32,
    input_frames: usize,
) -> Vec<SpeechSpan> {
    let min_speech = ms_to_frames(u64::from(config.min_speech_ms), scorer_rate);
    let min_silence = ms_to_frames(u64::from(config.min_silence_ms), scorer_rate);
    let pad = ms_to_frames(u64::from(config.pad_ms), scorer_rate);

    let mut found: Vec<(usize, usize)> = Vec::new();
    let mut open: Option<(usize, usize)> = None;
    let speech = config.speech_threshold;
    let silence = config.silence_threshold;
    for (index, scored) in scores.iter().copied().enumerate() {
        let frame_start = index * frame_len;
        let frame_end = ((index + 1) * frame_len).min(total);
        match &mut open {
            None if scored.is_some_and(|score| score >= speech) => {
                open = Some((frame_start, frame_end));
            }
            None => {}
            Some((_, end)) if scored.is_some_and(|score| score >= silence) => {
                *end = frame_end;
            }
            Some((start, end)) if frame_end.saturating_sub(*end) >= min_silence => {
                if end.saturating_sub(*start) >= min_speech {
                    found.push((*start, *end));
                }
                open = None;
            }
            Some(_) => {}
        }
    }
    if let Some((start, end)) = open
        && end.saturating_sub(start) >= min_speech
    {
        found.push((start, end));
    }

    let to_input = |sample: usize| -> usize {
        ((sample as u128 * u128::from(input_rate)) / u128::from(scorer_rate)) as usize
    };
    let mut spans: Vec<SpeechSpan> = Vec::with_capacity(found.len());
    for (start, end) in found {
        let start_frame = to_input(start.saturating_sub(pad)).min(input_frames);
        let end_frame = to_input((end + pad).min(total)).min(input_frames);
        match spans.last_mut() {
            Some(previous) if start_frame <= previous.end_frame => {
                previous.end_frame = previous.end_frame.max(end_frame);
            }
            _ if end_frame > start_frame => spans.push(SpeechSpan {
                start_frame,
                end_frame,
                sample_rate_hz: input_rate,
            }),
            _ => {}
        }
    }
    spans
}
