//! Clipboard snapshot types and format-restoration rules.
//!
//! Only value-backed `HGLOBAL` formats with well-defined byte payloads are copied and restored:
//! - Text: `CF_UNICODETEXT`, `CF_LOCALE` (and `CF_TEXT` / `CF_OEMTEXT` when `CF_UNICODETEXT` is
//!   absent)
//! - Rich text and links: `HTML Format`, `Rich Text Format`, `Rich Text Format Without Objects`,
//!   `CSV`, `UniformResourceLocatorW`, `UniformResourceLocator`
//! - Images: `CF_DIBV5`, `CF_DIB`, `CF_TIFF`, `PNG`, `JFIF`, `GIF` (the system synthesizes
//!   `CF_BITMAP` from DIB data on demand)
//! - Files: `CF_HDROP`, `Preferred DropEffect`
//! - Standard byte-backed interchange formats: `CF_WAVE`, `CF_RIFF`, `CF_SYLK`, `CF_DIF`
//!
//! Non-`HGLOBAL` handles (`CF_BITMAP`, `CF_PALETTE`, `CF_ENHMETAFILE`, `CF_METAFILEPICT`,
//! `CF_OWNERDISPLAY`, display/private/GDI ranges), OLE proxy formats, and unknown registered
//! formats are never byte-copied.

use crate::clipboard_formats_data::cf;

/// Registered format name that tells Windows clipboard history, cloud sync, and clipboard
/// monitors to ignore transient content.
pub const FORMAT_EXCLUDE_MONITOR: &str = "ExcludeClipboardContentFromMonitorProcessing";

/// Registered format name holding a little-endian `DWORD` (`0` = exclude, `1` = include) for
/// Windows clipboard history.
pub const FORMAT_CAN_INCLUDE_HISTORY: &str = "CanIncludeInClipboardHistory";

/// Registered format name holding a little-endian `DWORD` (`0` = exclude, `1` = include) for
/// Windows cloud clipboard synchronization.
pub const FORMAT_CAN_UPLOAD_CLOUD: &str = "CanUploadToCloudClipboard";

/// Registered formats with pure byte `HGLOBAL` payloads that are safe to copy and restore.
const SAFE_REGISTERED_FORMATS: &[&str] = &[
    "HTML Format",
    "Rich Text Format",
    "Rich Text Format Without Objects",
    "CSV",
    "UniformResourceLocatorW",
    "UniformResourceLocator",
    "PNG",
    "JFIF",
    "GIF",
    "Preferred DropEffect",
];

/// System/OLE metadata formats that are not user payload data and should not cause a restore to
/// be reported as partial when skipped.
const INTERNAL_METADATA_FORMATS: &[&str] = &[
    "DataObject",
    "Ole Private Data",
    FORMAT_EXCLUDE_MONITOR,
    FORMAT_CAN_INCLUDE_HISTORY,
    FORMAT_CAN_UPLOAD_CLOUD,
];

/// Identifies a Windows clipboard format: either a standard `CF_*` integer or a registered name.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ClipboardFormat {
    Standard(u32),
    Registered(String),
}

/// One saved clipboard format and its raw `HGLOBAL` bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardEntry {
    pub format: ClipboardFormat,
    pub data: Vec<u8>,
}

/// All formats saved from the clipboard, in the priority order Windows enumerated them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClipboardContents {
    pub entries: Vec<ClipboardEntry>,
}

impl ClipboardContents {
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipboardSnapshot {
    /// Complete snapshot (including an empty clipboard).
    Contents(ClipboardContents),
    /// Some formats were unsupported or unreadable; the rest are kept and restored.
    Partial(ClipboardContents),
    /// The clipboard held data, but none of it could be read safely. It must not be overwritten
    /// with an empty clipboard.
    Unreadable,
}

/// One format observed during enumeration, with its copied bytes when reading succeeded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObservedFormat {
    pub format: ClipboardFormat,
    pub data: Option<Vec<u8>>,
}

/// How a single clipboard format is handled when snapshotting the clipboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormatDisposition {
    /// Safe byte-backed `HGLOBAL` format to read and restore.
    Copyable,
    /// Automatically synthesized by Windows when a primary format is present; skipped without
    /// treating it as lost data if the primary format is preserved.
    Synthesized,
    /// System or OLE internal metadata; skipped without treating it as lost data.
    InternalMetadata,
    /// Non-`HGLOBAL`, private, or unverified format; never byte-copied and counted as lost.
    Unsupported,
}

pub fn is_registered_format_id(id: u32) -> bool {
    (cf::REGISTERED_FIRST..=cf::REGISTERED_LAST).contains(&id)
}

/// Classifies `format` given whether `has_unicode_text` and `has_dib` were enumerated on the
/// same clipboard.
pub fn classify_format(
    format: &ClipboardFormat,
    has_unicode_text: bool,
    has_dib: bool,
) -> FormatDisposition {
    match format {
        ClipboardFormat::Standard(id) => match *id {
            cf::UNICODETEXT
            | cf::LOCALE
            | cf::DIB
            | cf::DIBV5
            | cf::HDROP
            | cf::TIFF
            | cf::WAVE
            | cf::RIFF
            | cf::SYLK
            | cf::DIF => FormatDisposition::Copyable,
            cf::TEXT | cf::OEMTEXT => {
                if has_unicode_text {
                    FormatDisposition::Synthesized
                } else {
                    FormatDisposition::Copyable
                }
            }
            cf::BITMAP => {
                if has_dib {
                    FormatDisposition::Synthesized
                } else {
                    FormatDisposition::Unsupported
                }
            }
            _ => FormatDisposition::Unsupported,
        },
        ClipboardFormat::Registered(name) => {
            if SAFE_REGISTERED_FORMATS
                .iter()
                .any(|allowed| allowed.eq_ignore_ascii_case(name))
            {
                FormatDisposition::Copyable
            } else if INTERNAL_METADATA_FORMATS
                .iter()
                .any(|meta| meta.eq_ignore_ascii_case(name))
            {
                FormatDisposition::InternalMetadata
            } else {
                FormatDisposition::Unsupported
            }
        }
    }
}

/// Whether the clipboard reader should fetch `HGLOBAL` bytes for `format` during snapshotting.
pub fn should_read_format(format: &ClipboardFormat, has_unicode_text: bool, has_dib: bool) -> bool {
    classify_format(format, has_unicode_text, has_dib) == FormatDisposition::Copyable
}

impl ClipboardSnapshot {
    /// Builds a snapshot from every format enumerated on the clipboard.
    ///
    /// Formats synthesized by Windows from a preserved primary format (`CF_TEXT`/`CF_OEMTEXT`
    /// when `CF_UNICODETEXT` was actually read, `CF_BITMAP` when `CF_DIB` or `CF_DIBV5` was
    /// actually read) and internal metadata formats do not degrade the snapshot to `Partial`.
    pub fn from_read(observed: impl IntoIterator<Item = ObservedFormat>) -> Self {
        let items: Vec<ObservedFormat> = observed.into_iter().collect();
        if items.is_empty() {
            return Self::Contents(ClipboardContents::default());
        }

        let read_unicode_text = items.iter().any(|item| {
            item.format == ClipboardFormat::Standard(cf::UNICODETEXT) && item.data.is_some()
        });
        let read_dib = items.iter().any(|item| {
            matches!(item.format, ClipboardFormat::Standard(cf::DIB | cf::DIBV5))
                && item.data.is_some()
        });

        let mut entries = Vec::with_capacity(items.len());
        let mut left_out = false;

        for item in items {
            match classify_format(&item.format, read_unicode_text, read_dib) {
                FormatDisposition::Copyable => match item.data {
                    Some(data) => entries.push(ClipboardEntry {
                        format: item.format,
                        data,
                    }),
                    None => left_out = true,
                },
                FormatDisposition::Synthesized | FormatDisposition::InternalMetadata => {}
                FormatDisposition::Unsupported => left_out = true,
            }
        }

        let contents = ClipboardContents { entries };
        match (left_out, contents.is_empty()) {
            (false, _) => Self::Contents(contents),
            (true, true) => Self::Unreadable,
            (true, false) => Self::Partial(contents),
        }
    }

    /// What can be put back: everything, or the restorable subset; `None` when nothing could be
    /// saved from a non-empty clipboard.
    pub fn readable(&self) -> Option<&ClipboardContents> {
        match self {
            Self::Contents(contents) | Self::Partial(contents) => Some(contents),
            Self::Unreadable => None,
        }
    }
}

/// Encodes `text` as a NUL-terminated little-endian UTF-16 byte buffer for `CF_UNICODETEXT`.
pub fn encode_utf16_nul(text: &str) -> Vec<u8> {
    let mut bytes = Vec::with_capacity((text.len() + 1) * 2);
    for unit in text.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    bytes.extend_from_slice(&0_u16.to_le_bytes());
    bytes
}
