//! Live recognition tests driving the compiled macOS Swift `system-speech` helper with real
//! audio recordings or host locale asset state.
//!
//! Marked `#[ignore]` for default test runs; build the helper with
//! `node scripts/system-helpers/build.mjs`, set the required environment variables, and run with
//! `--ignored`.

mod system_speech_live_audio {
    mod multilingual;
    mod single;
    pub(crate) mod support;
}
