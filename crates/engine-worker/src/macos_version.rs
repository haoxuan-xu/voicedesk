//! Host macOS version detection and minimum version gating for bundled system helpers.

use std::fmt;
use std::sync::OnceLock;

use dictation_types::{AppError, AppResult};
use serde::Deserialize;

const SYSTEM_HELPERS_CONFIG: &str = include_str!("../../../helpers/system-helpers.json");
pub(crate) const SYSTEM_SPEECH_ENGINE: &str = "system-speech";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SystemHelpersConfig {
    minimum_macos_version: String,
}

/// Semantic operating system version (`major.minor.patch`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OsVersion {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
}

impl OsVersion {
    pub const fn new(major: u32, minor: u32, patch: u32) -> Self {
        Self {
            major,
            minor,
            patch,
        }
    }

    /// Parses a dotted numeric version string with 1 to 3 components (for example `"26"`,
    /// `"26.0"`, or `"26.7.2"`).
    pub fn parse(raw: &str) -> AppResult<Self> {
        let trimmed = raw.trim();
        let invalid =
            || AppError::validation(format!("'{trimmed}' is not a valid OS version string"));
        if trimmed.is_empty() {
            return Err(invalid());
        }
        let mut parts = trimmed.split('.');
        let parse_part = |part: &str| -> AppResult<u32> {
            if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
                return Err(invalid());
            }
            part.parse::<u32>().map_err(|_| invalid())
        };
        let major = parse_part(parts.next().ok_or_else(invalid)?)?;
        let minor = match parts.next() {
            Some(part) => parse_part(part)?,
            None => 0,
        };
        let patch = match parts.next() {
            Some(part) => parse_part(part)?,
            None => 0,
        };
        if parts.next().is_some() {
            return Err(invalid());
        }
        Ok(Self::new(major, minor, patch))
    }
}

impl fmt::Display for OsVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.patch == 0 {
            write!(f, "{}.{}", self.major, self.minor)
        } else {
            write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
        }
    }
}

/// Parses a system helper metadata object and extracts `minimumMacosVersion`.
pub fn parse_minimum_macos_version_json(json: &str) -> AppResult<OsVersion> {
    let config: SystemHelpersConfig = serde_json::from_str(json).map_err(|err| {
        AppError::validation(format!("system helper metadata is not valid: {err}"))
    })?;
    OsVersion::parse(&config.minimum_macos_version)
}

/// Minimum macOS version required by bundled system helpers.
pub fn minimum_system_helper_macos_version() -> OsVersion {
    static MINIMUM: OnceLock<OsVersion> = OnceLock::new();
    *MINIMUM.get_or_init(|| {
        parse_minimum_macos_version_json(SYSTEM_HELPERS_CONFIG)
            .expect("bundled system helper metadata must contain a valid minimumMacosVersion")
    })
}

/// Returns `Some(current)` when `current` is present and strictly below `minimum`, or `None`
/// when `current` satisfies `minimum` or is absent on non-macOS platforms.
pub fn macos_version_below_minimum(
    current: Option<OsVersion>,
    minimum: OsVersion,
) -> Option<OsVersion> {
    current.filter(|version| *version < minimum)
}

pub(crate) fn ensure_system_speech_os_supported(
    minimum: Option<OsVersion>,
    current: Option<OsVersion>,
) -> AppResult<()> {
    let Some(minimum) = minimum else {
        return Ok(());
    };
    if let Some(current) = macos_version_below_minimum(current, minimum) {
        return Err(AppError::system_speech_unsupported_os_version(format!(
            "system speech recognition requires macOS {minimum} or later (current: {current})"
        )));
    }
    Ok(())
}

/// Reads the running macOS product version via `sysctlbyname("kern.osproductversion")`, or
/// returns `None` off macOS.
#[cfg(target_os = "macos")]
pub fn current_macos_version() -> Option<OsVersion> {
    use std::ptr;

    let name = c"kern.osproductversion";
    let mut size: libc::size_t = 0;
    // SAFETY: passing null buffer queries the required byte length for `kern.osproductversion`.
    if unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            ptr::null_mut(),
            &raw mut size,
            ptr::null_mut(),
            0,
        )
    } != 0
        || size == 0
    {
        return None;
    }
    let mut buf = vec![0u8; size];
    // SAFETY: `buf` is valid for `size` writable bytes and `size` is updated with written length.
    if unsafe {
        libc::sysctlbyname(
            name.as_ptr(),
            buf.as_mut_ptr().cast(),
            &raw mut size,
            ptr::null_mut(),
            0,
        )
    } != 0
    {
        return None;
    }
    buf.truncate(size);
    while buf.last() == Some(&0) {
        buf.pop();
    }
    let text = std::str::from_utf8(&buf).ok()?;
    OsVersion::parse(text).ok()
}

#[cfg(not(target_os = "macos"))]
pub fn current_macos_version() -> Option<OsVersion> {
    None
}
