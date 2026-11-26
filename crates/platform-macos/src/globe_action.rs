//! Keeps the system's own action for a press of the Globe key on its own (the emoji viewer, a
//! switch of input source, dictation) from firing alongside a shortcut that is that press. The
//! window server runs the action ahead of every event tap, so the key cannot be taken from it;
//! the setting that names the action is held at doing nothing instead while the shortcut is in
//! use, and the user's own value is put back when it no longer is. The value is recorded in a
//! file first, so it is put back after a crash too.

use std::fs;
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

use dictation_types::{AppError, AppResult};
use serde::{Deserialize, Serialize};

/// The system's setting for a press of the Globe key on its own.
pub trait FnUsage: Send + Sync {
    /// The setting now; `None` when the system offers no way to read and change it.
    fn get(&self) -> Option<i32>;
    /// Changes the setting so that it applies at once.
    fn set(&self, value: i32);
    /// Whether the user's preferences hold the setting, rather than the system working it out
    /// from the keyboard and input sources.
    fn is_stored(&self) -> bool;
    /// Takes the setting out of the user's preferences, so the system works it out again.
    fn forget(&self);
}

/// The setting's value for doing nothing.
const DO_NOTHING: i32 = 0;
/// Changed when the recorded file changes shape; a file of another version is not trusted.
const RECORD_VERSION: u32 = 1;

/// The user's own setting, recorded before it is changed.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Original {
    version: u32,
    value: i32,
    stored: bool,
}

pub struct GlobeAction<U: FnUsage> {
    usage: U,
    record: PathBuf,
    held: Mutex<Option<Original>>,
}

impl<U: FnUsage> GlobeAction<U> {
    /// `record` is where the user's own setting is kept while it is held. One left by a run that
    /// ended without putting it back is taken over, so that run's change is not mistaken for the
    /// user's choice; if the user has chosen an action since, theirs stands.
    pub fn new(usage: U, record: PathBuf) -> Self {
        let held = fs::read(&record)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Original>(&bytes).ok())
            .filter(|original| original.version == RECORD_VERSION);
        let held = match held {
            Some(original) if usage.get() == Some(DO_NOTHING) => Some(original),
            _ => {
                let _ = fs::remove_file(&record);
                None
            }
        };
        Self {
            usage,
            record,
            held: Mutex::new(held),
        }
    }

    /// Holds the setting at doing nothing; already doing nothing, it is left alone.
    pub fn hold(&self) -> AppResult<()> {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        if held.is_some() {
            return Ok(());
        }
        let Some(value) = self.usage.get() else {
            return Err(AppError::hotkey(
                "the system's own action for the Globe key cannot be turned off here",
            ));
        };
        if value == DO_NOTHING {
            return Ok(());
        }
        let original = Original {
            version: RECORD_VERSION,
            value,
            stored: self.usage.is_stored(),
        };
        let bytes = serde_json::to_vec(&original)
            .map_err(|err| AppError::internal(format!("the Globe key setting: {err}")))?;
        fs::write(&self.record, bytes).map_err(|err| {
            AppError::storage(format!(
                "the Globe key setting could not be recorded: {err}"
            ))
        })?;
        *held = Some(original);
        self.usage.set(DO_NOTHING);
        Ok(())
    }

    /// Puts the user's own setting back, unless they chose another action while it was held.
    pub fn release(&self) {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(original) = held.take() else {
            return;
        };
        if self.usage.get() == Some(DO_NOTHING) {
            self.usage.set(original.value);
            if !original.stored {
                self.usage.forget();
            }
        }
        let _ = fs::remove_file(&self.record);
    }
}
