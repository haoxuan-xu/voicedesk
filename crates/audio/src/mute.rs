//! Temporarily mutes system audio output while recording and restores it on stop, cancel, failure,
//! exit, or next startup after an unexpected crash.

use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use dictation_api::SystemAudioMuter;
use dictation_types::{AppError, AppResult};
use serde::{Deserialize, Serialize};

/// Bumped when the persisted recovery file layout changes; mismatched versions are ignored.
const RECORD_VERSION: u32 = 1;

/// Formats an error together with its full `source()` chain for diagnostic logs.
pub(crate) fn format_error_chain(error: &(dyn Error + 'static)) -> String {
    let mut chain = error.to_string();
    let mut current = error.source();
    while let Some(source) = current {
        chain.push_str(": ");
        chain.push_str(&source.to_string());
        current = source.source();
    }
    chain
}

/// Snapshot of the host system audio output state captured before muting.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutputMuteSnapshot {
    /// Platform-specific backend identifier (e.g. `coreaudio`, `wasapi`, `wpctl`, `pactl`, `alsa`).
    pub backend: String,
    /// Stable device or control identifier used to restore the same output after a restart.
    pub target_id: Option<String>,
    /// Control mechanism and pre-mute values needed to restore the original output state.
    pub control: MuteControlSnapshot,
}

impl OutputMuteSnapshot {
    /// Returns true when the output was already silent (muted or at zero/minimum volume), so
    /// muting should leave the system untouched and never unmute it later.
    pub fn is_already_silent(&self) -> bool {
        match &self.control {
            MuteControlSnapshot::Switch { muted, .. } => *muted,
            MuteControlSnapshot::ScalarVolumes { channels } => {
                channels.is_empty() || channels.iter().all(|(_, volume)| *volume <= 0.0)
            }
            MuteControlSnapshot::IntegerVolumes {
                min_value,
                channels,
            } => channels.is_empty() || channels.iter().all(|(_, volume)| *volume <= *min_value),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum MuteControlSnapshot {
    /// Hardware or OS mute switch (channel element indices when per-channel, empty for master).
    Switch {
        muted: bool,
        #[serde(default)]
        channels: Vec<u32>,
    },
    /// Normalized `0.0..=1.0` per-channel volumes for devices that lack a settable mute switch.
    ScalarVolumes { channels: Vec<(u32, f32)> },
    /// Raw mixer channel volumes with a hardware minimum value (used by ALSA fallback controls).
    IntegerVolumes {
        min_value: i64,
        channels: Vec<(i32, i64)>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PersistedMuteState {
    version: u32,
    snapshot: OutputMuteSnapshot,
}

/// Platform-specific operations for querying, muting, and restoring system audio output.
pub trait OutputMuteBackend: Send + Sync {
    /// Reads the current mute or volume state of the active default system output device.
    fn capture_current(&self) -> AppResult<OutputMuteSnapshot>;

    /// Reads the current mute or volume state of the output named in `snapshot` (falling back
    /// to the current default output device when the original device is no longer present).
    fn read_for(&self, snapshot: &OutputMuteSnapshot) -> AppResult<OutputMuteSnapshot>;

    /// Mutes the output described by `snapshot` (or sets its volume to zero/minimum).
    fn apply_mute(&self, snapshot: &OutputMuteSnapshot) -> AppResult<()>;

    /// Restores the output described by `snapshot` to its captured unmuted state and volume.
    fn restore(&self, snapshot: &OutputMuteSnapshot) -> AppResult<()>;
}

/// Guard that records pre-mute audio output state on disk before silencing system audio,
/// restores it on [`SystemAudioMuter::restore`] or drop, and recovers orphaned state on startup.
pub struct SystemMuteGuard<B: OutputMuteBackend> {
    backend: B,
    record_path: PathBuf,
    held: Mutex<Option<OutputMuteSnapshot>>,
}

impl<B: OutputMuteBackend> SystemMuteGuard<B> {
    /// Creates a guard backed by `record_path`. If a valid recovery file remains from a previous
    /// run that crashed or was killed while muted, restores the system output immediately.
    pub fn new(backend: B, record_path: PathBuf) -> Self {
        recover_persisted_state(&backend, &record_path);
        Self {
            backend,
            record_path,
            held: Mutex::new(None),
        }
    }

    /// Returns whether this guard currently holds a mute it applied.
    pub fn is_holding(&self) -> bool {
        self.held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_some()
    }
}

impl<B: OutputMuteBackend> SystemAudioMuter for SystemMuteGuard<B> {
    fn mute(&self) -> AppResult<()> {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        if held.is_some() {
            return Ok(());
        }
        let snapshot = self.backend.capture_current().inspect_err(|error| {
            log::error!(
                target: "audio::mute",
                "Failed to read system output audio state before muting: {}",
                format_error_chain(error)
            );
        })?;
        if snapshot.is_already_silent() {
            log::debug!(
                target: "audio::mute",
                "System output audio is already muted/silent (backend={}); leaving untouched",
                snapshot.backend
            );
            return Ok(());
        }
        write_persisted_state(&self.record_path, &snapshot)?;
        if let Err(error) = self.backend.apply_mute(&snapshot) {
            log::error!(
                target: "audio::mute",
                "Failed to mute system output audio (backend={}): {}",
                snapshot.backend,
                format_error_chain(&error)
            );
            remove_record_file(&self.record_path);
            return Err(error);
        }
        *held = Some(snapshot);
        Ok(())
    }

    fn restore(&self) -> AppResult<()> {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(snapshot) = held.take() else {
            return Ok(());
        };
        restore_snapshot(&self.backend, &self.record_path, &snapshot, "recording end")
    }
}

impl<B: OutputMuteBackend> Drop for SystemMuteGuard<B> {
    fn drop(&mut self) {
        let held = self.held.get_mut().unwrap_or_else(PoisonError::into_inner);
        let Some(snapshot) = held.take() else {
            return;
        };
        if let Err(error) = restore_snapshot(&self.backend, &self.record_path, &snapshot, "drop") {
            log::error!(
                target: "audio::mute",
                "Failed to restore system output audio while dropping mute guard: {}",
                format_error_chain(&error)
            );
        }
    }
}

fn write_persisted_state(path: &Path, snapshot: &OutputMuteSnapshot) -> AppResult<()> {
    let payload = PersistedMuteState {
        version: RECORD_VERSION,
        snapshot: snapshot.clone(),
    };
    let bytes = serde_json::to_vec(&payload).map_err(|error| {
        let chain = format_error_chain(&error);
        log::error!(
            target: "audio::mute",
            "Failed to serialize system mute recovery record: {chain}"
        );
        AppError::internal(format!("could not serialize mute recovery state: {chain}"))
    })?;
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
        && let Err(error) = fs::create_dir_all(parent)
    {
        let chain = format_error_chain(&error);
        log::error!(
            target: "audio::mute",
            "Failed to create directory for mute recovery file: {chain}"
        );
        return Err(AppError::storage(format!(
            "could not create mute recovery directory: {chain}"
        )));
    }
    fs::write(path, bytes).map_err(|error| {
        let chain = format_error_chain(&error);
        log::error!(
            target: "audio::mute",
            "Failed to write mute recovery file: {chain}"
        );
        AppError::storage(format!("could not record system mute state: {chain}"))
    })
}

fn remove_record_file(path: &Path) {
    if let Err(error) = fs::remove_file(path)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        log::warn!(
            target: "audio::mute",
            "Failed to remove mute recovery file: {}",
            format_error_chain(&error)
        );
    }
}

fn recover_persisted_state<B: OutputMuteBackend>(backend: &B, path: &Path) {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
        Err(error) => {
            log::warn!(
                target: "audio::mute",
                "Could not read leftover mute recovery file on startup: {}",
                format_error_chain(&error)
            );
            return;
        }
    };
    let persisted = match serde_json::from_slice::<PersistedMuteState>(&bytes) {
        Ok(state) if state.version == RECORD_VERSION => state,
        Ok(state) => {
            log::warn!(
                target: "audio::mute",
                "Ignoring mute recovery file with unsupported version {}",
                state.version
            );
            remove_record_file(path);
            return;
        }
        Err(error) => {
            log::warn!(
                target: "audio::mute",
                "Removing corrupt mute recovery file on startup: {}",
                format_error_chain(&error)
            );
            remove_record_file(path);
            return;
        }
    };
    log::info!(
        target: "audio::mute",
        "Found leftover system mute record from a prior run (backend={}); attempting recovery",
        persisted.snapshot.backend
    );
    if let Err(error) = restore_snapshot(backend, path, &persisted.snapshot, "startup recovery") {
        log::error!(
            target: "audio::mute",
            "Startup recovery could not restore system output audio: {}",
            format_error_chain(&error)
        );
    }
}

fn restore_snapshot<B: OutputMuteBackend>(
    backend: &B,
    record_path: &Path,
    snapshot: &OutputMuteSnapshot,
    reason: &str,
) -> AppResult<()> {
    match backend.read_for(snapshot) {
        Ok(current) if !current.is_already_silent() => {
            log::info!(
                target: "audio::mute",
                "Skipping system audio restore during {reason} because output is already unmuted"
            );
            remove_record_file(record_path);
            return Ok(());
        }
        Ok(_) => {}
        Err(error) => {
            log::warn!(
                target: "audio::mute",
                "Could not verify current mute state before {reason} restore (attempting restore anyway): {}",
                format_error_chain(&error)
            );
        }
    }
    if let Err(error) = backend.restore(snapshot) {
        log::error!(
            target: "audio::mute",
            "Failed to restore system output audio during {reason} (backend={}): {}",
            snapshot.backend,
            format_error_chain(&error)
        );
        return Err(error);
    }
    remove_record_file(record_path);
    Ok(())
}

/// Host operating system output mute backend (Core Audio on macOS, WASAPI on Windows,
/// PipeWire/PulseAudio/ALSA on Linux).
#[derive(Debug, Default, Clone, Copy)]
pub struct SystemOutputMuteBackend;

impl SystemOutputMuteBackend {
    pub const fn new() -> Self {
        Self
    }
}

impl OutputMuteBackend for SystemOutputMuteBackend {
    fn capture_current(&self) -> AppResult<OutputMuteSnapshot> {
        #[cfg(target_os = "macos")]
        {
            crate::mute_macos::capture_current()
        }
        #[cfg(target_os = "windows")]
        {
            crate::mute_windows::capture_current()
        }
        #[cfg(target_os = "linux")]
        {
            crate::mute_linux::capture_current()
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        {
            Err(AppError::unsupported(format!(
                "muting system audio output is not supported on {}",
                std::env::consts::OS
            )))
        }
    }

    fn read_for(&self, snapshot: &OutputMuteSnapshot) -> AppResult<OutputMuteSnapshot> {
        #[cfg(target_os = "macos")]
        {
            crate::mute_macos::read_for(snapshot)
        }
        #[cfg(target_os = "windows")]
        {
            crate::mute_windows::read_for(snapshot)
        }
        #[cfg(target_os = "linux")]
        {
            crate::mute_linux::read_for(snapshot)
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        {
            let _ = snapshot;
            Err(AppError::unsupported(format!(
                "muting system audio output is not supported on {}",
                std::env::consts::OS
            )))
        }
    }

    fn apply_mute(&self, snapshot: &OutputMuteSnapshot) -> AppResult<()> {
        #[cfg(target_os = "macos")]
        {
            crate::mute_macos::apply_mute(snapshot)
        }
        #[cfg(target_os = "windows")]
        {
            crate::mute_windows::apply_mute(snapshot)
        }
        #[cfg(target_os = "linux")]
        {
            crate::mute_linux::apply_mute(snapshot)
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        {
            let _ = snapshot;
            Err(AppError::unsupported(format!(
                "muting system audio output is not supported on {}",
                std::env::consts::OS
            )))
        }
    }

    fn restore(&self, snapshot: &OutputMuteSnapshot) -> AppResult<()> {
        #[cfg(target_os = "macos")]
        {
            crate::mute_macos::restore(snapshot)
        }
        #[cfg(target_os = "windows")]
        {
            crate::mute_windows::restore(snapshot)
        }
        #[cfg(target_os = "linux")]
        {
            crate::mute_linux::restore(snapshot)
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        {
            let _ = snapshot;
            Err(AppError::unsupported(format!(
                "muting system audio output is not supported on {}",
                std::env::consts::OS
            )))
        }
    }
}

#[cfg(test)]
#[path = "mute_tests.rs"]
mod tests;
