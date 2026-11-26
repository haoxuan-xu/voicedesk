use std::time::Duration;

use dictation_types::{
    AppError, AppResult, AudioCaptureConfig, AudioChunk, AudioDevice, InputLevel, SoundCuePlayback,
};

/// One recording in progress, started by [`AudioSource::start_capture`]. Audio is mono at the
/// requested sample rate; each piece is handed out once, by [`read_chunk`](Self::read_chunk)
/// or else by [`stop`](Self::stop). A recording that ends by itself keeps what it recorded.
pub trait AudioCaptureSession: Send {
    /// The next chunk of audio, waiting at most `wait` for one to be ready. `None` when none
    /// became ready in time, or at once when the recording has ended by itself and everything
    /// was read. An error after [`stop`](Self::stop) or [`cancel`](Self::cancel).
    fn read_chunk(&mut self, wait: Duration) -> AppResult<Option<AudioChunk>>;

    /// Returns the audio not read yet, which may be empty. Works after the recording ended by
    /// itself too; an error when the session was already stopped or cancelled.
    fn stop(&mut self) -> AppResult<AudioChunk>;

    /// Discards the audio not read yet. Cancelling a session that has already ended does
    /// nothing.
    fn cancel(&mut self) -> AppResult<()>;

    /// Whether the session is still taking audio: not stopped, cancelled or ended by itself.
    fn is_active(&self) -> bool;

    /// Why the recording ended by itself, if it did.
    fn interruption(&self) -> Option<AppError>;

    /// How many short glitches the device reported, after which recording went on.
    fn dropouts(&self) -> u32;

    /// Readable from anywhere while recording goes on; reads 0 once the recording has ended.
    fn level(&self) -> InputLevel;

    /// True while microphone capture has delivered only strict-zero samples past the configured
    /// no-signal threshold without ending the recording; clears once non-zero sound arrives.
    fn no_signal(&self) -> bool {
        false
    }
}

pub trait AudioSource: Send + Sync {
    fn list_devices(&self) -> AppResult<Vec<AudioDevice>>;

    /// The device the system marks as default; `None` when none is marked.
    fn default_device(&self) -> AppResult<Option<AudioDevice>> {
        Ok(self.list_devices()?.into_iter().find(|d| d.is_default))
    }

    /// The session delivers audio in the format `config` asks for; the source converts from
    /// whatever the device records in.
    fn start_capture(&self, config: AudioCaptureConfig) -> AppResult<Box<dyn AudioCaptureSession>>;
}

/// Temporarily mutes system audio output while recording and restores the prior state afterwards.
/// Implementations must leave already-muted output untouched.
pub trait SystemAudioMuter: Send + Sync {
    /// Mutes system output if not already muted and records the prior state for restoration.
    /// Calling while already holding a mute is a no-op.
    fn mute(&self) -> AppResult<()>;

    /// Restores the state captured by [`mute`](Self::mute), if this muter changed it.
    /// Calling when nothing is held is a no-op.
    fn restore(&self) -> AppResult<()>;
}

/// Enumerates system audio output devices and plays short dictation feedback cues.
pub trait SoundCuePlayer: Send + Sync {
    /// Lists currently available system audio output devices with their system names.
    fn list_output_devices(&self) -> AppResult<Vec<AudioDevice>>;

    /// Plays a short sound cue. When `blocking` is true, returns only after playback completes
    /// and any acoustic guard elapses so subsequent capture does not record the cue.
    fn play(&self, playback: &SoundCuePlayback, blocking: bool) -> AppResult<()>;
}
