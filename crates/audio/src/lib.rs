//! Capturing audio, converting its format and finding speech in it. The target sample rate
//! always comes from the caller; nothing here knows about a particular engine.

mod capture_buffer;
pub mod capture_device;
mod config;
mod decode;
mod device_inbox;
mod encode;
mod measure;
mod microphone;
mod microphone_session;
mod mono;
mod mute;
mod mute_linux;
#[cfg(target_os = "macos")]
mod mute_macos;
#[cfg(target_os = "windows")]
mod mute_windows;
mod resample;
mod segment;
mod sound_cues;
mod speech_scorer;
mod speech_span;
mod staging;
mod stream_resampler;
mod system_audio;
#[cfg(target_os = "macos")]
mod system_audio_hal;
#[cfg(target_os = "macos")]
mod system_audio_macos;
#[cfg(target_os = "macos")]
mod system_audio_pcm;
mod system_audio_session;
pub mod system_audio_tap;
mod tuning;
mod voice_detection;
mod wav;

pub use capture_buffer::CaptureBuffer;
pub use config::{AudioConfig, BUNDLED_CONFIG};
pub use decode::decode_audio;
pub use device_inbox::DeviceInbox;
pub use encode::encode_audio;
pub use measure::loudness;
pub use microphone::MicrophoneSource;
pub use microphone_session::MicrophoneSession;
pub use mono::downmix_to_mono;
pub use mute::{
    MuteControlSnapshot, OutputMuteBackend, OutputMuteSnapshot, SystemMuteGuard,
    SystemOutputMuteBackend,
};
pub use resample::resample_to_mono;
pub use segment::{AudioSegment, SegmentationConfig, quietest_cut, segment_speech};
pub use sound_cues::CpalSoundCuePlayer;
pub use speech_scorer::NeuralSpeechScorer;
pub use speech_span::{SpeechSpan, keep_speech};
pub use staging::{
    AudioStager, STAGING_PREFIX, STAGING_SUFFIX, recover_staged_wav, recover_staged_wav_bytes,
};
pub use stream_resampler::StreamResampler;
pub use system_audio::SystemAudioSource;
pub use system_audio_session::SystemAudioSession;
pub use tuning::{
    CaptureTuning, EncodingTuning, ResampleTuning, SegmentationTuning, SoundCueTuning,
};
pub use voice_detection::{FrameScorer, VoiceDetectionConfig, VoiceDetector};
