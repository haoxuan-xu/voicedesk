//! Looks for another application that watches keys, and says so in the capsule: the shortcut
//! may then answer in both applications, or only in the other. It looks when the capsule's page
//! says it is listening, as a note sent before then is lost, and when an application starts or
//! quits; never on a timer.

use std::sync::{Mutex, PoisonError};
use std::thread;
use std::time::Duration;

use tauri::{AppHandle, Emitter, Manager};

use super::Dictation;
use super::saved::SavedDictation;
use super::views::DictationView;

/// The processes already told of; one is told of again only after it quits and starts once more.
static TOLD: Mutex<Vec<u32>> = Mutex::new(Vec::new());

fn wanted(saved: &SavedDictation) -> bool {
    saved
        .shortcut_shared_notice
        .unwrap_or(crate::app_config().initial_settings.shortcut_shared_notice)
}

fn look(app: &AppHandle) {
    let Some(dictation) = app.try_state::<Dictation>() else {
        return;
    };
    let Some(monitor) = &dictation.conflicts else {
        return;
    };
    let watching = monitor.processes_watching_keys();
    let mut told = TOLD.lock().unwrap_or_else(PoisonError::into_inner);
    let new = watching.iter().any(|process| !told.contains(process));
    *told = watching;
    if new && super::load(app).is_some_and(|saved| wanted(&saved)) {
        let prefs = dictation.overlay_prefs();
        if prefs.enabled {
            crate::capsule::show(app, prefs.position);
        } else {
            crate::system_notification::send(
                app,
                super::overlay::shortcut_shared_notification(crate::i18n::locale_text),
            );
        }
        let _ = app.emit("dictation", DictationView::ShortcutShared);
    }
}

/// The capsule's page is listening.
#[tauri::command]
pub(crate) fn capsule_ready(app: AppHandle) {
    look(&app);
}

pub(crate) fn watch(app: AppHandle) {
    let Some(dictation) = app.try_state::<Dictation>() else {
        return;
    };
    let Some(monitor) = &dictation.conflicts else {
        return;
    };
    let wait = Duration::from_millis(crate::app_config().shortcut_check_after_launch_ms);
    let callback_app = app.clone();
    monitor.on_applications_changed(Box::new(move || {
        let app = callback_app.clone();
        thread::spawn(move || {
            thread::sleep(wait);
            look(&app);
        });
    }));
}
