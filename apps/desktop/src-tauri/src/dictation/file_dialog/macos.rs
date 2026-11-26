//! Native macOS save panel configured so the file extension and format remain visible.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::mpsc;

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, NSObjectProtocol};
use objc2::{MainThreadMarker, msg_send, sel};
use objc2_app_kit::{NSModalResponse, NSModalResponseOK, NSSavePanel, NSWindow};
use objc2_foundation::{NSArray, NSString, NSURL};
use tauri::AppHandle;

use super::format_macos_save_message;
use crate::dictation::problem::{Problem, internal, storage};

#[link(name = "UniformTypeIdentifiers", kind = "framework")]
unsafe extern "C" {}

/// Resolves a `UTType` for `extension` using the system `UniformTypeIdentifiers` framework
/// (available from macOS 11.0).
pub(super) fn uttype_for_extension(extension: &str) -> Option<Retained<AnyObject>> {
    let cls = AnyClass::get(c"UTType")?;
    let ext = NSString::from_str(extension);
    // SAFETY: `+[UTType typeWithFilenameExtension:]` takes an `NSString *` and returns a nullable
    unsafe { msg_send![cls, typeWithFilenameExtension: &*ext] }
}

pub(super) async fn pick_save_path(
    app: &AppHandle,
    window: &tauri::WebviewWindow,
    title: &str,
    directory: Option<&Path>,
    suggested_name: &str,
    filter_name: &str,
    extension: Option<&str>,
) -> Result<Option<PathBuf>, Problem> {
    let (tx, rx) = mpsc::sync_channel(1);
    let window = window.clone();
    let directory = directory.map(Path::to_path_buf);
    let suggested_name = suggested_name.to_owned();
    let message = format_macos_save_message(title, filter_name, extension);
    let extension = extension.map(ToOwned::to_owned);

    app.run_on_main_thread(move || {
        let Some(mtm) = MainThreadMarker::new() else {
            let _ = tx.send(None);
            return;
        };
        let panel = NSSavePanel::savePanel(mtm);
        panel.setCanCreateDirectories(true);
        panel.setAllowsOtherFileTypes(false);
        panel.setCanSelectHiddenExtension(false);

        if let Some(ext) = extension.as_deref() {
            if let Some(uttype) = uttype_for_extension(ext) {
                let types = NSArray::from_retained_slice(&[uttype]);
                // SAFETY: `-[NSSavePanel setAllowedContentTypes:]` expects `NSArray<UTType *>`
                let _: () = unsafe { msg_send![&*panel, setAllowedContentTypes: &*types] };
                if panel.respondsToSelector(sel!(setShowsContentTypes:)) {
                    panel.setShowsContentTypes(true);
                }
            } else {
                let exts = NSArray::from_retained_slice(&[NSString::from_str(ext)]);
                #[allow(deprecated)]
                panel.setAllowedFileTypes(Some(&exts));
            }
        }

        if let Some(dir) = directory.as_deref().and_then(Path::to_str) {
            let url = NSURL::fileURLWithPath_isDirectory(&NSString::from_str(dir), true);
            panel.setDirectoryURL(Some(&url));
        }

        panel.setExtensionHidden(false);
        panel.setNameFieldStringValue(&NSString::from_str(&suggested_name));
        if !message.is_empty() {
            panel.setMessage(Some(&NSString::from_str(&message)));
        }

        let tx_cell = Cell::new(Some(tx));
        let panel_for_handler = panel.clone();
        let completion = RcBlock::new(move |response: NSModalResponse| {
            let picked = if response == NSModalResponseOK {
                panel_for_handler
                    .URL()
                    .and_then(|url| url.path())
                    .map(|path| PathBuf::from(path.to_string()))
            } else {
                None
            };
            if let Some(sender) = tx_cell.take() {
                let _ = sender.send(picked);
            }
        });

        if let Ok(raw_window) = window.ns_window() {
            // SAFETY: `window.ns_window()` yields a live `NSWindow *` on the main thread.
            let ns_window = unsafe { &*(raw_window as *const NSWindow) };
            panel.beginSheetModalForWindow_completionHandler(ns_window, &completion);
        } else {
            panel.beginWithCompletionHandler(&completion);
        }
    })
    .map_err(storage)?;

    tauri::async_runtime::spawn_blocking(move || rx.recv())
        .await
        .map_err(internal)?
        .map_err(internal)
}
