use std::sync::Mutex;

use audio::{
    AudioConfig, NeuralSpeechScorer, VoiceDetector, downmix_to_mono, quietest_cut, segment_speech,
};
use dictation_types::{AppResult, AudioChunk};
use pipeline::SpeechSplitter;

use crate::clock::MS_PER_SECOND;
use crate::config::CuttingConfig;

/// Finds the speech in a recording; a recording longer than the engine takes at once is cut
/// at pauses, a shorter one goes whole.
pub(crate) struct VoiceSplitter {
    detector: Mutex<VoiceDetector<NeuralSpeechScorer>>,
    /// Unpadded detector configured for live pause cutting: padded spans join across every pause
    /// shorter than twice the padding, and a dedicated silence threshold + pause duration
    /// compensates for neural VAD hangover so natural inter-clause pauses cut reliably.
    cutting: Mutex<VoiceDetector<NeuralSpeechScorer>>,
    audio: AudioConfig,
    max_secs: Option<u32>,
    cutting_config: CuttingConfig,
}

impl VoiceSplitter {
    /// Speech is cut at pauses once `cutting_config.cut_after_ms` is gathered, and proactively
    /// at the quietest window once unbroken speech reaches `cutting_config.soft_cut_max_ms`.
    pub(crate) fn new(
        audio: AudioConfig,
        max_secs: Option<u32>,
        cutting_config: CuttingConfig,
    ) -> AppResult<Self> {
        cutting_config.validate()?;
        let detector = VoiceDetector::new(
            audio.voice_detection.clone(),
            NeuralSpeechScorer::new(),
            audio.resampling.clone(),
        )?;
        let mut unpadded = audio.voice_detection.clone();
        unpadded.pad_ms = 0;
        unpadded.min_silence_ms = cutting_config.cut_min_silence_ms;
        unpadded.silence_threshold = cutting_config.cut_silence_threshold;
        let cutting = VoiceDetector::new(
            unpadded,
            NeuralSpeechScorer::new(),
            audio.resampling.clone(),
        )?;
        Ok(Self {
            detector: Mutex::new(detector),
            cutting: Mutex::new(cutting),
            audio,
            max_secs,
            cutting_config,
        })
    }
}

impl SpeechSplitter for VoiceSplitter {
    fn split(&self, recording: &AudioChunk) -> AppResult<Vec<AudioChunk>> {
        let spans = self
            .detector
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .detect(recording)?;
        if spans.is_empty() {
            return Ok(Vec::new());
        }
        let rate = u64::from(recording.sample_rate_hz);
        match self.max_secs {
            Some(secs) if recording.samples.len() as u64 > u64::from(secs) * rate => {
                let limits = self
                    .audio
                    .segmentation
                    .for_max(u64::from(secs) * MS_PER_SECOND);
                Ok(segment_speech(recording, &spans, &limits)?
                    .into_iter()
                    .map(|piece| piece.audio)
                    .collect())
            }
            _ => Ok(vec![recording.clone()]),
        }
    }

    fn finished_until(&self, pending: &AudioChunk) -> AppResult<Option<usize>> {
        let channels = usize::from(pending.channels.max(1));
        let total = pending.samples.len() / channels;
        let rate = u64::from(pending.sample_rate_hz);
        let frames = |ms: u64| (ms * rate / MS_PER_SECOND) as usize;
        let pause = frames(u64::from(self.cutting_config.cut_min_silence_ms));
        let spans = self
            .cutting
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .detect_incremental(pending)?;
        let Some(last) = spans.last() else {
            let kept = pause.max(frames(u64::from(self.audio.voice_detection.pad_ms)));
            return Ok((total > kept).then(|| total - kept));
        };
        let cut_after = frames(u64::from(self.cutting_config.cut_after_ms));
        if total < cut_after {
            return Ok(None);
        }
        let finished = if last.end_frame + pause <= total {
            let candidate = last.end_frame + pause / 2;
            (candidate >= cut_after).then_some(candidate)
        } else {
            spans
                .windows(2)
                .rev()
                .map(|pair| (pair[0].end_frame + pair[1].start_frame) / 2)
                .find(|&mid| mid >= cut_after)
        };
        if finished.is_some() {
            return Ok(finished);
        }
        let soft_cap_ms = match self.max_secs {
            Some(secs) => {
                u64::from(self.cutting_config.soft_cut_max_ms).min(u64::from(secs) * MS_PER_SECOND)
            }
            None => u64::from(self.cutting_config.soft_cut_max_ms),
        };
        let soft_cap = frames(soft_cap_ms);
        if total >= soft_cap {
            let tail_guard = frames(u64::from(self.cutting_config.soft_cut_tail_guard_ms));
            let search_to = total.saturating_sub(tail_guard);
            if cut_after < search_to {
                let cut = if pending.channels == 1 {
                    quietest_cut(
                        &pending.samples,
                        pending.sample_rate_hz,
                        self.cutting_config.soft_cut_quiet_window_ms,
                        cut_after,
                        search_to,
                    )
                } else {
                    let mono = downmix_to_mono(&pending.samples, pending.channels)?;
                    quietest_cut(
                        &mono,
                        pending.sample_rate_hz,
                        self.cutting_config.soft_cut_quiet_window_ms,
                        cut_after,
                        search_to,
                    )
                };
                return Ok(Some(cut));
            }
            return Ok(Some(total));
        }
        Ok(None)
    }
}

#[cfg(test)]
#[path = "voice_splitter_tests.rs"]
mod tests;
