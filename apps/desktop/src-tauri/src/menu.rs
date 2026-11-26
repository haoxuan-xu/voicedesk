use configuration::DesktopPlatform;
#[cfg(target_os = "macos")]
use objc2::MainThreadMarker;
#[cfg(target_os = "macos")]
use objc2_app_kit::{NSApplication, NSImage};
#[cfg(target_os = "macos")]
use objc2_foundation::NSString;
use tauri::menu::{
    AboutMetadata, HELP_SUBMENU_ID, IsMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu,
    WINDOW_SUBMENU_ID,
};
use tauri::{AppHandle, Emitter, Wry};

use crate::app_behavior::format_error_chain;
use crate::i18n::text;

const SETTINGS: &str = "settings";
const NAV_HOME: &str = "nav-home";
const NAV_HISTORY: &str = "nav-history";
const NAV_DICTIONARY: &str = "nav-dictionary";
const OPEN_LOGS_FOLDER: &str = "help-open-logs-folder";
const EDIT_UNDO: &str = "edit-undo";
const EDIT_REDO: &str = "edit-redo";
const QUIT: &str = "quit";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PredefinedKind {
    About(String),
    Services(String),
    Hide(String),
    HideOthers(String),
    ShowAll(String),
    Quit(String),
    CloseWindow(String),
    Undo(String),
    Redo(String),
    Cut(String),
    Copy(String),
    Paste(String),
    SelectAll(String),
    Fullscreen(String),
    Minimize(String),
    Maximize(String),
    BringAllToFront(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MenuEntry {
    Item {
        id: &'static str,
        label: String,
        accelerator: Option<&'static str>,
    },
    Predefined(PredefinedKind),
    Separator,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SubmenuSpec {
    pub(crate) id: Option<&'static str>,
    pub(crate) title: String,
    pub(crate) entries: Vec<MenuEntry>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MenuAction {
    ToggleSettings,
    NavigatePage(&'static str),
    OpenLogsFolder,
    EditAction(&'static str),
    Quit,
}

pub(crate) fn menu_blueprint(
    platform: DesktopPlatform,
    app_name: &str,
    translate: impl Fn(&str, &[(&str, &str)]) -> String,
) -> Vec<SubmenuSpec> {
    let named = [("name", app_name)];
    let item = |id: &'static str, key: &str, accelerator: Option<&'static str>| MenuEntry::Item {
        id,
        label: translate(key, &named),
        accelerator,
    };
    let nav_items = |with_fullscreen: bool| {
        let mut entries = vec![
            item(NAV_HOME, "menu.home", Some("CmdOrCtrl+1")),
            item(NAV_HISTORY, "menu.history", Some("CmdOrCtrl+2")),
            item(NAV_DICTIONARY, "menu.dictionary", Some("CmdOrCtrl+3")),
        ];
        if with_fullscreen {
            entries.push(MenuEntry::Separator);
            entries.push(MenuEntry::Predefined(PredefinedKind::Fullscreen(
                translate("menu.fullscreen", &[]),
            )));
        }
        entries
    };
    match platform {
        DesktopPlatform::Macos => vec![
            SubmenuSpec {
                id: None,
                title: app_name.to_owned(),
                entries: vec![
                    MenuEntry::Predefined(PredefinedKind::About(translate("menu.about", &named))),
                    MenuEntry::Separator,
                    item(SETTINGS, "menu.settings", Some("CmdOrCtrl+,")),
                    MenuEntry::Separator,
                    MenuEntry::Predefined(PredefinedKind::Services(translate(
                        "menu.services",
                        &[],
                    ))),
                    MenuEntry::Separator,
                    MenuEntry::Predefined(PredefinedKind::Hide(translate("menu.hide", &named))),
                    MenuEntry::Predefined(PredefinedKind::HideOthers(translate(
                        "menu.hideOthers",
                        &[],
                    ))),
                    MenuEntry::Predefined(PredefinedKind::ShowAll(translate("menu.showAll", &[]))),
                    MenuEntry::Separator,
                    MenuEntry::Predefined(PredefinedKind::Quit(translate("menu.quit", &named))),
                ],
            },
            SubmenuSpec {
                id: None,
                title: translate("menu.file", &[]),
                entries: vec![MenuEntry::Predefined(PredefinedKind::CloseWindow(
                    translate("menu.closeWindow", &[]),
                ))],
            },
            SubmenuSpec {
                id: None,
                title: translate("menu.edit", &[]),
                entries: vec![
                    MenuEntry::Predefined(PredefinedKind::Undo(translate("menu.undo", &[]))),
                    MenuEntry::Predefined(PredefinedKind::Redo(translate("menu.redo", &[]))),
                    MenuEntry::Separator,
                    MenuEntry::Predefined(PredefinedKind::Cut(translate("menu.cut", &[]))),
                    MenuEntry::Predefined(PredefinedKind::Copy(translate("menu.copy", &[]))),
                    MenuEntry::Predefined(PredefinedKind::Paste(translate("menu.paste", &[]))),
                    MenuEntry::Predefined(PredefinedKind::SelectAll(translate(
                        "menu.selectAll",
                        &[],
                    ))),
                ],
            },
            SubmenuSpec {
                id: None,
                title: translate("menu.view", &[]),
                entries: nav_items(true),
            },
            SubmenuSpec {
                id: Some(WINDOW_SUBMENU_ID),
                title: translate("menu.window", &[]),
                entries: vec![
                    MenuEntry::Predefined(PredefinedKind::Minimize(translate(
                        "menu.minimize",
                        &[],
                    ))),
                    MenuEntry::Predefined(PredefinedKind::Maximize(translate("menu.zoom", &[]))),
                    MenuEntry::Separator,
                    MenuEntry::Predefined(PredefinedKind::BringAllToFront(translate(
                        "menu.bringAllToFront",
                        &[],
                    ))),
                    MenuEntry::Separator,
                    MenuEntry::Predefined(PredefinedKind::CloseWindow(translate(
                        "menu.closeWindow",
                        &[],
                    ))),
                ],
            },
            SubmenuSpec {
                id: Some(HELP_SUBMENU_ID),
                title: translate("menu.help", &[]),
                entries: vec![item(OPEN_LOGS_FOLDER, "menu.openLogsFolder", None)],
            },
        ],
        DesktopPlatform::Windows | DesktopPlatform::Linux | DesktopPlatform::LinuxWayland => {
            let (undo_entry, redo_entry) = if platform == DesktopPlatform::Windows {
                (
                    MenuEntry::Predefined(PredefinedKind::Undo(translate("menu.undo", &[]))),
                    MenuEntry::Predefined(PredefinedKind::Redo(translate("menu.redo", &[]))),
                )
            } else {
                (
                    item(EDIT_UNDO, "menu.undo", Some("CmdOrCtrl+Z")),
                    item(EDIT_REDO, "menu.redo", Some("CmdOrCtrl+Shift+Z")),
                )
            };
            vec![
                SubmenuSpec {
                    id: None,
                    title: translate("menu.file", &[]),
                    entries: vec![
                        item(SETTINGS, "menu.settings", Some("CmdOrCtrl+,")),
                        MenuEntry::Separator,
                        item(QUIT, "menu.quit", None),
                    ],
                },
                SubmenuSpec {
                    id: None,
                    title: translate("menu.edit", &[]),
                    entries: vec![
                        undo_entry,
                        redo_entry,
                        MenuEntry::Separator,
                        MenuEntry::Predefined(PredefinedKind::Cut(translate("menu.cut", &[]))),
                        MenuEntry::Predefined(PredefinedKind::Copy(translate("menu.copy", &[]))),
                        MenuEntry::Predefined(PredefinedKind::Paste(translate("menu.paste", &[]))),
                        MenuEntry::Predefined(PredefinedKind::SelectAll(translate(
                            "menu.selectAll",
                            &[],
                        ))),
                    ],
                },
                SubmenuSpec {
                    id: None,
                    title: translate("menu.view", &[]),
                    entries: nav_items(false),
                },
                SubmenuSpec {
                    id: None,
                    title: translate("menu.help", &[]),
                    entries: vec![
                        item(OPEN_LOGS_FOLDER, "menu.openLogsFolder", None),
                        MenuEntry::Separator,
                        MenuEntry::Predefined(PredefinedKind::About(translate(
                            "menu.about",
                            &named,
                        ))),
                    ],
                },
            ]
        }
    }
}

pub(crate) fn action_for_menu_id(id: &str) -> Option<MenuAction> {
    match id {
        SETTINGS => Some(MenuAction::ToggleSettings),
        NAV_HOME => Some(MenuAction::NavigatePage("home")),
        NAV_HISTORY => Some(MenuAction::NavigatePage("history")),
        NAV_DICTIONARY => Some(MenuAction::NavigatePage("dictionary")),
        OPEN_LOGS_FOLDER => Some(MenuAction::OpenLogsFolder),
        EDIT_UNDO => Some(MenuAction::EditAction("undo")),
        EDIT_REDO => Some(MenuAction::EditAction("redo")),
        QUIT => Some(MenuAction::Quit),
        _ => None,
    }
}

fn perform_action(app: &AppHandle, action: MenuAction) {
    match action {
        MenuAction::ToggleSettings => {
            crate::show_main_window(app);
            if let Err(error) = app.emit("toggle-settings", ()) {
                log::error!(
                    target: "voicedeck::menu",
                    "could not emit toggle-settings from menu: {}",
                    format_error_chain(&error)
                );
            }
        }
        MenuAction::NavigatePage(page) => {
            crate::show_main_window(app);
            if let Err(error) = app.emit("navigate-page", page) {
                log::error!(
                    target: "voicedeck::menu",
                    "could not emit navigate-page '{page}' from menu: {}",
                    format_error_chain(&error)
                );
            }
        }
        MenuAction::OpenLogsFolder => {
            let handle = app.clone();
            tauri::async_runtime::spawn_blocking(move || {
                if let Err(error) = crate::app_behavior::open_logs_folder_for(&handle) {
                    log::error!(
                        target: "voicedeck::menu",
                        "could not open logs folder from menu: {}",
                        error.message
                    );
                }
            });
        }
        MenuAction::EditAction(command) => {
            if let Err(error) = app.emit("edit-action", command) {
                log::error!(
                    target: "voicedeck::menu",
                    "could not emit edit-action '{command}' from menu: {}",
                    format_error_chain(&error)
                );
            }
        }
        MenuAction::Quit => app.exit(0),
    }
}

pub fn setup(app: &AppHandle) -> tauri::Result<()> {
    rebuild(app)?;
    app.on_menu_event(|app, event| {
        if let Some(action) = action_for_menu_id(event.id().as_ref()) {
            perform_action(app, action);
        }
    });
    Ok(())
}

fn materialize_entry(
    app: &AppHandle,
    entry: &MenuEntry,
    about_metadata: &AboutMetadata<'_>,
) -> tauri::Result<Box<dyn IsMenuItem<Wry>>> {
    match entry {
        MenuEntry::Item {
            id,
            label,
            accelerator,
        } => Ok(Box::new(MenuItem::with_id(
            app,
            id,
            label,
            true,
            *accelerator,
        )?)),
        MenuEntry::Separator => Ok(Box::new(PredefinedMenuItem::separator(app)?)),
        MenuEntry::Predefined(kind) => {
            let item = match kind {
                PredefinedKind::About(label) => {
                    PredefinedMenuItem::about(app, Some(label), Some(about_metadata.clone()))?
                }
                PredefinedKind::Services(label) => PredefinedMenuItem::services(app, Some(label))?,
                PredefinedKind::Hide(label) => PredefinedMenuItem::hide(app, Some(label))?,
                PredefinedKind::HideOthers(label) => {
                    PredefinedMenuItem::hide_others(app, Some(label))?
                }
                PredefinedKind::ShowAll(label) => PredefinedMenuItem::show_all(app, Some(label))?,
                PredefinedKind::Quit(label) => PredefinedMenuItem::quit(app, Some(label))?,
                PredefinedKind::CloseWindow(label) => {
                    PredefinedMenuItem::close_window(app, Some(label))?
                }
                PredefinedKind::Undo(label) => PredefinedMenuItem::undo(app, Some(label))?,
                PredefinedKind::Redo(label) => PredefinedMenuItem::redo(app, Some(label))?,
                PredefinedKind::Cut(label) => PredefinedMenuItem::cut(app, Some(label))?,
                PredefinedKind::Copy(label) => PredefinedMenuItem::copy(app, Some(label))?,
                PredefinedKind::Paste(label) => PredefinedMenuItem::paste(app, Some(label))?,
                PredefinedKind::SelectAll(label) => {
                    PredefinedMenuItem::select_all(app, Some(label))?
                }
                PredefinedKind::Fullscreen(label) => {
                    PredefinedMenuItem::fullscreen(app, Some(label))?
                }
                PredefinedKind::Minimize(label) => PredefinedMenuItem::minimize(app, Some(label))?,
                PredefinedKind::Maximize(label) => PredefinedMenuItem::maximize(app, Some(label))?,
                PredefinedKind::BringAllToFront(label) => {
                    PredefinedMenuItem::bring_all_to_front(app, Some(label))?
                }
            };
            Ok(Box::new(item))
        }
    }
}

pub fn rebuild(app: &AppHandle) -> tauri::Result<()> {
    let name = app.package_info().name.clone();
    let about_metadata = AboutMetadata {
        name: Some(name.clone()),
        version: Some(app.package_info().version.to_string()),
        copyright: app.config().bundle.copyright.clone(),
        ..Default::default()
    };
    let specs = menu_blueprint(DesktopPlatform::current(), &name, text);
    let mut submenus: Vec<Submenu<Wry>> = Vec::with_capacity(specs.len());
    for spec in &specs {
        let mut items = Vec::with_capacity(spec.entries.len());
        for entry in &spec.entries {
            items.push(materialize_entry(app, entry, &about_metadata)?);
        }
        let refs: Vec<&dyn IsMenuItem<Wry>> = items.iter().map(Box::as_ref).collect();
        let submenu = match spec.id {
            Some(id) => Submenu::with_id_and_items(app, id, &spec.title, true, &refs)?,
            None => Submenu::with_items(app, &spec.title, true, &refs)?,
        };
        submenus.push(submenu);
    }
    let refs: Vec<&dyn IsMenuItem<Wry>> = submenus
        .iter()
        .map(|submenu| submenu as &dyn IsMenuItem<Wry>)
        .collect();
    let menu = Menu::with_items(app, &refs)?;
    #[cfg(target_os = "macos")]
    app.set_menu(menu)?;
    #[cfg(not(target_os = "macos"))]
    if let Some(window) = tauri::Manager::get_webview_window(app, crate::MAIN_WINDOW) {
        window.set_menu(menu)?;
    }
    #[cfg(target_os = "macos")]
    {
        let named = [("name", name.as_str())];
        set_symbols(app, vec![(text("menu.settings", &named), "gear")]);
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn set_symbols(app: &AppHandle, symbols: Vec<(String, &'static str)>) {
    let scheduled = app.run_on_main_thread(move || {
        let Some(main_thread) = MainThreadMarker::new() else {
            return;
        };
        let app_menu = NSApplication::sharedApplication(main_thread)
            .mainMenu()
            .and_then(|menu| menu.itemAtIndex(0))
            .and_then(|item| item.submenu());
        let Some(app_menu) = app_menu else {
            return;
        };
        for (title, symbol) in symbols {
            if let Some(item) = app_menu.itemWithTitle(&NSString::from_str(&title)) {
                let image = NSImage::imageWithSystemSymbolName_accessibilityDescription(
                    &NSString::from_str(symbol),
                    None,
                );
                item.setImage(image.as_deref());
            }
        }
    });
    if let Err(error) = scheduled {
        log::error!(
            target: "voicedeck::menu",
            "could not set menu symbols: {}",
            format_error_chain(&error)
        );
    }
}

#[cfg(test)]
#[path = "menu_tests.rs"]
mod tests;
