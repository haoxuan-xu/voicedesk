use dictation_types::{AppResult, AudioChunk};

/// Cuts a recording into the pieces of speech in it, each mono at the sample rate the speech
/// engine takes and no longer than it takes at once, in order. No speech gives no pieces.
pub trait SpeechSplitter: Send + Sync {
    fn split(&self, recording: &AudioChunk) -> AppResult<Vec<AudioChunk>>;

    /// While recording goes on: where the audio heard so far is cut, as a frame of `pending`,
    /// once it is long enough to be recognised apart and what comes before the cut is
    /// finished, a pause having followed it. `None` while it is kept together.
    fn finished_until(&self, pending: &AudioChunk) -> AppResult<Option<usize>>;
}
