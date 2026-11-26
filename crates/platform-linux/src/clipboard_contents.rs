//! Saved X11 `CLIPBOARD` selection payloads and target-type safety classification.

/// X11 property item bit-width for byte-oriented selection data.
pub const FORMAT_BYTES: u8 = 8;

/// X11 property item bit-width for 16-bit selection data.
pub const FORMAT_U16: u8 = 16;

/// X11 property item bit-width for 32-bit selection data.
pub const FORMAT_U32: u8 = 32;

/// Privacy hint target recognized by common Linux clipboard managers to omit transient text
/// from clipboard history.
pub const PASSWORD_MANAGER_HINT_TARGET: &str = "x-kde-passwordManagerHint";

/// One target representation captured from an X11 `CLIPBOARD` selection owner, preserving its
/// target atom name, property type atom name, item bit-width (`8`, `16` or `32`) and raw bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipboardEntry {
    pub target: String,
    pub type_name: String,
    pub format: u8,
    pub data: Vec<u8>,
}

impl ClipboardEntry {
    pub fn utf8(target: impl Into<String>, text: &str) -> Self {
        Self {
            target: target.into(),
            type_name: "UTF8_STRING".to_owned(),
            format: FORMAT_BYTES,
            data: text.as_bytes().to_vec(),
        }
    }
}

/// Everything safely captured from the X11 `CLIPBOARD` selection, in target order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClipboardContents {
    pub entries: Vec<ClipboardEntry>,
}

impl ClipboardContents {
    pub fn empty() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn entry_for(&self, target: &str) -> Option<&ClipboardEntry> {
        self.entries.iter().find(|entry| entry.target == target)
    }
}

/// Result of snapshotting the X11 `CLIPBOARD` before a temporary paste.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClipboardSnapshot {
    /// Everything on the clipboard (including an empty clipboard) was captured cleanly.
    Contents(ClipboardContents),
    /// Some data targets were unsupported, too large, or refused by the owner, and were omitted;
    /// the remaining safe targets can still be restored with a diagnostic note.
    Partial(ClipboardContents),
    /// The clipboard had an owner, yet nothing safe could be read from it. Restoring an empty
    /// clipboard would destroy what was there, so restoration is skipped.
    Unreadable,
}

impl ClipboardSnapshot {
    /// Builds a snapshot from the saved entries and whether any non-metadata target was dropped
    /// (unsupported, unreadable, timed out, or over size limit).
    ///
    /// `has_owner` distinguishes an empty clipboard (`false` -> `Contents(empty)`) from a live
    /// owner whose targets yielded no readable data (`true` -> `Unreadable`).
    pub fn from_captured(
        has_owner: bool,
        entries: Vec<ClipboardEntry>,
        dropped_data_targets: bool,
    ) -> Self {
        if !has_owner {
            return Self::Contents(ClipboardContents::empty());
        }
        let contents = ClipboardContents { entries };
        match (dropped_data_targets, contents.is_empty()) {
            (false, false) => Self::Contents(contents),
            (true, false) => Self::Partial(contents),
            (_, true) => Self::Unreadable,
        }
    }

    /// Contents that may be put back, or `None` when restoring would overwrite unreadable data.
    pub fn readable(&self) -> Option<&ClipboardContents> {
        match self {
            Self::Contents(contents) | Self::Partial(contents) => Some(contents),
            Self::Unreadable => None,
        }
    }
}

/// How a target advertised in X11 `TARGETS` should be treated when saving `CLIPBOARD` for
/// restoration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetKind {
    /// ICCCM protocol control or metadata targets (never saved as payload and never requested
    /// destructively, e.g. `DELETE`); skipping them does not count as lost clipboard data.
    Metadata,
    /// Well-known pure-data targets safe to read and serve back on restore.
    SafeData,
    /// Application-private or unrecognized targets: not read, and counted as omitted data.
    Unsupported,
}

/// Classifies an X11 selection target atom name according to ICCCM and standard MIME data types.
pub fn classify_target(name: &str) -> TargetKind {
    if is_metadata_target(name) {
        return TargetKind::Metadata;
    }
    if is_safe_data_target(name) {
        return TargetKind::SafeData;
    }
    TargetKind::Unsupported
}

fn is_metadata_target(name: &str) -> bool {
    matches!(
        name,
        "TARGETS"
            | "TIMESTAMP"
            | "MULTIPLE"
            | "ATOM_PAIR"
            | "DELETE"
            | "INSERT_SELECTION"
            | "INSERT_PROPERTY"
            | "SAVE_TARGETS"
            | "TASK"
            | "LENGTH"
            | "OWNER_OS"
            | "HOST_NAME"
            | "HOSTNAME"
            | "USER"
            | "CLASS"
            | "NAME"
            | "CLIENT_WINDOW"
            | "PROCESS"
            | "FILE_NAME"
            | "LIST_LENGTH"
            | "CHARACTER_POSITION"
            | "LINE_NUMBER"
            | "COLUMN_NUMBER"
            | "SPAN"
            | "MODULE"
            | "PROCEDURE"
            | "IP_ADDRESS"
            | "NET_ADDRESS"
            | PASSWORD_MANAGER_HINT_TARGET
    )
}

fn is_safe_data_target(name: &str) -> bool {
    if matches!(name, "UTF8_STRING" | "STRING" | "COMPOUND_TEXT" | "TEXT") {
        return true;
    }
    let normalized = normalize_mime(name);
    matches!(
        normalized.as_str(),
        "text/plain"
            | "text/plain;charset=utf-8"
            | "text/html"
            | "text/html;charset=utf-8"
            | "text/rtf"
            | "application/rtf"
            | "text/richtext"
            | "text/csv"
            | "text/markdown"
            | "text/uri-list"
            | "x-special/gnome-copied-files"
            | "application/x-kde-cutselection"
            | "image/png"
            | "image/jpeg"
            | "image/gif"
            | "image/bmp"
            | "image/webp"
            | "image/tiff"
            | "image/svg+xml"
    )
}

fn normalize_mime(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for ch in name.chars() {
        if !ch.is_ascii_whitespace() {
            out.push(ch.to_ascii_lowercase());
        }
    }
    out
}

/// Whether a `SelectionRequest` for `target` represents an application reading offered text, as
/// opposed to probing metadata such as `TARGETS`, `TIMESTAMP` or privacy hints.
pub fn is_offered_text_target(name: &str) -> bool {
    if matches!(name, "UTF8_STRING" | "STRING" | "TEXT") {
        return true;
    }
    matches!(
        normalize_mime(name).as_str(),
        "text/plain" | "text/plain;charset=utf-8"
    )
}

/// Encodes `text` for legacy X11 `STRING` (ISO-8859-1) consumers, replacing non-Latin-1
/// characters with `?`.
pub fn encode_latin1(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    for ch in text.chars() {
        if let Ok(byte) = u8::try_from(u32::from(ch)) {
            out.push(byte);
        } else {
            out.push(b'?');
        }
    }
    out
}
