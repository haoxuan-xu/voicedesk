//! Runs recognition engines in worker processes, so an engine that crashes or hangs takes
//! down only its worker, and a stuck recognition can be stopped by ending the worker.

mod client;
mod command;
mod host;
pub mod macos_version;
mod pipe_slot;
mod session;
mod session_start;
mod system_assets;
mod wire;
mod wire_assets;
mod wire_error;
mod worker;

pub use client::WorkerBackend;
pub use command::{WorkerCommand, isolated_backends, isolated_backends_for};
pub use host::{reply_output, serve};
pub use macos_version::{
    OsVersion, current_macos_version, macos_version_below_minimum,
    minimum_system_helper_macos_version, parse_minimum_macos_version_json,
};
pub use system_assets::{
    install_system_speech_asset, install_system_speech_asset_for_macos_version,
    query_system_speech_assets, query_system_speech_assets_for_macos_version,
    release_system_speech_asset, release_system_speech_asset_for_macos_version,
};
pub use wire_assets::{
    SystemSpeechAssetInstalled, SystemSpeechAssetProgress, SystemSpeechAssetReleased,
    SystemSpeechAssetState, SystemSpeechAssetStatus, SystemSpeechLocaleStatus,
};
