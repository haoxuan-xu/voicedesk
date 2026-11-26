//! Shared protocol constants and in-memory selection payloads served by the Wayland data-control
//! clipboard backend.

#[cfg(target_os = "linux")]
use std::sync::Arc;

#[cfg(target_os = "linux")]
use crate::clipboard_contents::{
    ClipboardContents, ClipboardEntry, ClipboardSnapshot, FORMAT_BYTES,
    PASSWORD_MANAGER_HINT_TARGET, encode_latin1, is_offered_text_target,
};
#[cfg(target_os = "linux")]
use crate::insertion_parts::{OwnershipToken, TextOffer};

/// Which background Wayland clipboard protocol the active compositor provides.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaylandClipboardSupport {
    /// Standardized `ext_data_control_manager_v1` protocol is active.
    ExtDataControl,
    /// Legacy `zwlr_data_control_manager_v1` protocol is active.
    WlrDataControl,
    /// The compositor does not expose a background data-control protocol. Paste methods fall back
    /// to simulated typing and `CopyOnly` returns `Unsupported`.
    Unavailable,
}

#[cfg(target_os = "linux")]
pub(crate) mod proto {
    pub(crate) const EXT_DATA_CONTROL_MANAGER: &str = "ext_data_control_manager_v1";
    pub(crate) const WLR_DATA_CONTROL_MANAGER: &str = "zwlr_data_control_manager_v1";
    pub(crate) const WL_SEAT_INTERFACE: &str = "wl_seat";

    pub(crate) const WL_DISPLAY_SYNC: u16 = 0;
    pub(crate) const WL_DISPLAY_GET_REGISTRY: u16 = 1;
    pub(crate) const WL_DISPLAY_EV_ERROR: u16 = 0;
    pub(crate) const WL_DISPLAY_EV_DELETE_ID: u16 = 1;
    pub(crate) const WL_REGISTRY_BIND: u16 = 0;
    pub(crate) const WL_REGISTRY_EV_GLOBAL: u16 = 0;
    pub(crate) const WL_CALLBACK_EV_DONE: u16 = 0;

    pub(crate) const DC_MANAGER_CREATE_DATA_SOURCE: u16 = 0;
    pub(crate) const DC_MANAGER_GET_DATA_DEVICE: u16 = 1;
    pub(crate) const DC_MANAGER_DESTROY: u16 = 2;
    pub(crate) const DC_DEVICE_SET_SELECTION: u16 = 0;
    pub(crate) const DC_DEVICE_DESTROY: u16 = 1;
    pub(crate) const DC_DEVICE_EV_DATA_OFFER: u16 = 0;
    pub(crate) const DC_DEVICE_EV_SELECTION: u16 = 1;
    pub(crate) const DC_DEVICE_EV_FINISHED: u16 = 2;
    pub(crate) const DC_DEVICE_EV_PRIMARY_SELECTION: u16 = 3;
    pub(crate) const DC_SOURCE_OFFER: u16 = 0;
    pub(crate) const DC_SOURCE_DESTROY: u16 = 1;
    pub(crate) const DC_SOURCE_EV_SEND: u16 = 0;
    pub(crate) const DC_SOURCE_EV_CANCELLED: u16 = 1;
    pub(crate) const DC_OFFER_RECEIVE: u16 = 0;
    pub(crate) const DC_OFFER_DESTROY: u16 = 1;
    pub(crate) const DC_OFFER_EV_OFFER: u16 = 0;
}

#[cfg(target_os = "linux")]
pub(crate) const TEXT_MIME_TYPES: &[&str] = &[
    "text/plain;charset=utf-8",
    "text/plain",
    "UTF8_STRING",
    "STRING",
    "TEXT",
];

#[cfg(target_os = "linux")]
pub(crate) enum OwnedWaylandSelection {
    None,
    Text {
        token: OwnershipToken,
        text: String,
        transient: bool,
        offer: Option<Arc<TextOffer>>,
    },
    Restored {
        token: OwnershipToken,
        contents: ClipboardContents,
    },
}

#[cfg(target_os = "linux")]
impl OwnedWaylandSelection {
    pub(crate) fn token(&self) -> Option<OwnershipToken> {
        match self {
            Self::None => None,
            Self::Text { token, .. } | Self::Restored { token, .. } => Some(*token),
        }
    }

    pub(crate) fn notify_read(&self) {
        if let Self::Text {
            offer: Some(offer), ..
        } = self
        {
            offer.note_read();
        }
    }

    pub(crate) fn notify_replaced(&self) {
        if let Self::Text {
            offer: Some(offer), ..
        } = self
        {
            offer.note_replaced();
        }
    }

    pub(crate) fn offered_mime_types(&self) -> Vec<String> {
        match self {
            Self::None => Vec::new(),
            Self::Text { transient, .. } => {
                let mut mimes: Vec<String> =
                    TEXT_MIME_TYPES.iter().map(|&s| s.to_owned()).collect();
                if *transient {
                    mimes.push(PASSWORD_MANAGER_HINT_TARGET.to_owned());
                }
                mimes
            }
            Self::Restored { contents, .. } => {
                let mut mimes = Vec::with_capacity(contents.entries.len());
                for entry in &contents.entries {
                    if !mimes.contains(&entry.target) {
                        mimes.push(entry.target.clone());
                    }
                }
                mimes
            }
        }
    }

    /// Returns `(payload_bytes, counts_as_paste_read)` for one `data_source.send(mime, fd)`.
    pub(crate) fn payload_for(&self, mime: &str) -> Option<(Vec<u8>, bool)> {
        match self {
            Self::None => None,
            Self::Text {
                text, transient, ..
            } => {
                if mime == "STRING" {
                    Some((encode_latin1(text), true))
                } else if is_offered_text_target(mime) {
                    Some((text.as_bytes().to_vec(), true))
                } else if *transient && mime == PASSWORD_MANAGER_HINT_TARGET {
                    Some((b"secret".to_vec(), false))
                } else {
                    None
                }
            }
            Self::Restored { contents, .. } => contents
                .entry_for(mime)
                .map(|entry| (entry.data.clone(), false)),
        }
    }

    pub(crate) fn snapshot_self(&self) -> ClipboardSnapshot {
        match self {
            Self::None => ClipboardSnapshot::Contents(ClipboardContents::empty()),
            Self::Restored { contents, .. } => ClipboardSnapshot::Contents(contents.clone()),
            Self::Text { text, .. } => {
                let entries = vec![
                    ClipboardEntry {
                        target: "text/plain;charset=utf-8".to_owned(),
                        type_name: "text/plain;charset=utf-8".to_owned(),
                        format: FORMAT_BYTES,
                        data: text.as_bytes().to_vec(),
                    },
                    ClipboardEntry {
                        target: "text/plain".to_owned(),
                        type_name: "text/plain".to_owned(),
                        format: FORMAT_BYTES,
                        data: text.as_bytes().to_vec(),
                    },
                    ClipboardEntry::utf8("UTF8_STRING", text),
                    ClipboardEntry {
                        target: "STRING".to_owned(),
                        type_name: "STRING".to_owned(),
                        format: FORMAT_BYTES,
                        data: encode_latin1(text),
                    },
                ];
                ClipboardSnapshot::Contents(ClipboardContents { entries })
            }
        }
    }
}
