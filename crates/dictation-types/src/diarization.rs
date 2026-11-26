use crate::{AppError, AppResult};

/// One time interval attributed to a speaker, measured in milliseconds from the start of the audio.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpeakerSegment {
    pub start_ms: u64,
    pub end_ms: u64,
    /// Zero-based speaker index within a single diarization result.
    pub speaker: u32,
}

impl SpeakerSegment {
    /// Fails when the segment ends before it starts.
    pub fn new(start_ms: u64, end_ms: u64, speaker: u32) -> AppResult<Self> {
        if end_ms < start_ms {
            return Err(AppError::validation(
                "speaker segment end_ms must be greater than or equal to start_ms",
            ));
        }
        Ok(Self {
            start_ms,
            end_ms,
            speaker,
        })
    }

    pub fn duration_ms(&self) -> u64 {
        self.end_ms.saturating_sub(self.start_ms)
    }
}

/// Per-call options for speaker diarization.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DiarizationOptions {
    /// Expected number of speakers when known; `None` lets clustering decide.
    pub speaker_count_hint: Option<u32>,
}

impl DiarizationOptions {
    /// No speaker count hint; the diarizer decides the speaker count from clustering.
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_speaker_count_hint(mut self, count: u32) -> Self {
        self.speaker_count_hint = Some(count);
        self
    }

    pub fn validate(&self) -> AppResult<()> {
        if self.speaker_count_hint == Some(0) {
            return Err(AppError::validation(
                "speaker_count_hint must be greater than 0 when specified",
            ));
        }
        Ok(())
    }
}
