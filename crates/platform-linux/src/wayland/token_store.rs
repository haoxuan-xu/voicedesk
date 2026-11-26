//! Caller-configured persistence for the `org.freedesktop.portal.RemoteDesktop` restore token.
//!
//! The file path is supplied by the caller rather than hardcoded by this crate. Writes use a
//! sibling temporary file with owner-only permissions and atomic rename so a crash never leaves
//! a half-written token.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use dictation_types::{AppError, AppResult};

static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(1);

#[cfg(unix)]
const OWNER_READ_WRITE_MODE: u32 = 0o600;

/// Loads and atomically saves a RemoteDesktop portal restore token at an optional caller path.
#[derive(Debug, Clone)]
pub struct RestoreTokenStore {
    path: Option<PathBuf>,
}

impl RestoreTokenStore {
    pub fn new(path: Option<PathBuf>) -> AppResult<Self> {
        if let Some(ref path) = path {
            if path.as_os_str().is_empty() {
                return Err(AppError::validation("restore token path must not be empty"));
            }
            if path.file_name().is_none() {
                return Err(AppError::validation(
                    "restore token path must name a file, not a directory",
                ));
            }
        }
        Ok(Self { path })
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn has_path(&self) -> bool {
        self.path.is_some()
    }

    /// Reads the stored restore token, returning `Ok(None)` when no path is configured, the file
    /// does not exist yet, or the file is empty/whitespace.
    pub fn load(&self) -> AppResult<Option<String>> {
        let Some(path) = &self.path else {
            return Ok(None);
        };
        match fs::read_to_string(path) {
            Ok(raw) => {
                let trimmed = raw.trim();
                Ok((!trimmed.is_empty()).then(|| trimmed.to_owned()))
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(AppError::storage(format!(
                "could not read RemoteDesktop restore token: {err}"
            ))),
        }
    }

    /// Atomically persists `token` to the configured path. A blank token or absent path is a
    /// no-op.
    pub fn save(&self, token: &str) -> AppResult<()> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        let trimmed = token.trim();
        if trimmed.is_empty() {
            return Ok(());
        }
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent).map_err(|err| {
                AppError::storage(format!(
                    "could not create directory for RemoteDesktop restore token: {err}"
                ))
            })?;
        }

        let tmp = sibling_temp_path(path);
        let write_result = write_private_file(&tmp, trimmed.as_bytes());
        if let Err(err) = write_result {
            let _ = fs::remove_file(&tmp);
            return Err(AppError::storage(format!(
                "could not write RemoteDesktop restore token: {err}"
            )));
        }
        if let Err(err) = fs::rename(&tmp, path) {
            let _ = fs::remove_file(&tmp);
            return Err(AppError::storage(format!(
                "could not replace RemoteDesktop restore token: {err}"
            )));
        }
        Ok(())
    }
}

fn sibling_temp_path(path: &Path) -> PathBuf {
    let seq = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
    let base = path
        .file_name()
        .map(|name| name.to_string_lossy())
        .unwrap_or_default();
    let tmp_name = format!(".{base}.tmp.{}.{}", std::process::id(), seq);
    match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.join(tmp_name),
        _ => PathBuf::from(tmp_name),
    }
}

fn write_private_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(OWNER_READ_WRITE_MODE);
    }
    let mut file = options.open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}
