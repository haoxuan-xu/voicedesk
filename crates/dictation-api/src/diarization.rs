use dictation_types::{AppResult, DiarizationOptions, ProviderId, SpeakerSegment};

/// Splits a mono recording into time-ordered segments attributed to speakers.
pub trait SpeakerDiarizer: Send + Sync {
    fn id(&self) -> ProviderId;

    /// Input sample rate expected by the diarizer, in Hz.
    fn sample_rate_hz(&self) -> u32;

    /// Diarizes mono PCM samples (`f32` between -1 and 1) at `sample_rate_hz`.
    /// Returned segments are ordered by start time, then end time.
    fn diarize(
        &self,
        samples: &[f32],
        sample_rate_hz: u32,
        opts: DiarizationOptions,
    ) -> AppResult<Vec<SpeakerSegment>>;
}
