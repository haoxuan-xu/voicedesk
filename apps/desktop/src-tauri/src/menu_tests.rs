use configuration::DesktopPlatform;

use super::*;
use crate::i18n::text_for;

#[test]
fn macos_menu_includes_view_navigation_bring_all_to_front_and_help_actions_in_every_language() {
    for language in ["en", "zh-CN", "zh-TW"] {
        let submenus = menu_blueprint(DesktopPlatform::Macos, "VoiceDeck", |key, values| {
            text_for(language, key, values)
        });
        assert_eq!(submenus.len(), 6, "{language}");

        let view = &submenus[3];
        assert_eq!(view.title, text_for(language, "menu.view", &[]));
        assert_eq!(
            view.entries,
            vec![
                MenuEntry::Item {
                    id: NAV_HOME,
                    label: text_for(language, "menu.home", &[]),
                    accelerator: Some("CmdOrCtrl+1"),
                },
                MenuEntry::Item {
                    id: NAV_HISTORY,
                    label: text_for(language, "menu.history", &[]),
                    accelerator: Some("CmdOrCtrl+2"),
                },
                MenuEntry::Item {
                    id: NAV_DICTIONARY,
                    label: text_for(language, "menu.dictionary", &[]),
                    accelerator: Some("CmdOrCtrl+3"),
                },
                MenuEntry::Separator,
                MenuEntry::Predefined(PredefinedKind::Fullscreen(text_for(
                    language,
                    "menu.fullscreen",
                    &[],
                ))),
            ]
        );

        let window = &submenus[4];
        assert_eq!(window.title, text_for(language, "menu.window", &[]));
        assert!(
            window
                .entries
                .contains(&MenuEntry::Predefined(PredefinedKind::BringAllToFront(
                    text_for(language, "menu.bringAllToFront", &[])
                )))
        );

        let help = &submenus[5];
        assert_eq!(help.title, text_for(language, "menu.help", &[]));
        assert_eq!(
            help.entries,
            vec![MenuEntry::Item {
                id: OPEN_LOGS_FOLDER,
                label: text_for(language, "menu.openLogsFolder", &[]),
                accelerator: None,
            }]
        );
    }
}

#[test]
fn windows_and_linux_menus_include_undo_redo_view_navigation_and_help_actions() {
    for (platform, expect_predefined_undo) in [
        (DesktopPlatform::Windows, true),
        (DesktopPlatform::Linux, false),
        (DesktopPlatform::LinuxWayland, false),
    ] {
        for language in ["en", "zh-CN", "zh-TW"] {
            let submenus = menu_blueprint(platform, "VoiceDeck", |key, values| {
                text_for(language, key, values)
            });
            assert_eq!(submenus.len(), 4, "{platform:?} {language}");

            let edit = &submenus[1];
            assert_eq!(edit.title, text_for(language, "menu.edit", &[]));
            if expect_predefined_undo {
                assert_eq!(
                    edit.entries[0],
                    MenuEntry::Predefined(PredefinedKind::Undo(text_for(
                        language,
                        "menu.undo",
                        &[]
                    )))
                );
                assert_eq!(
                    edit.entries[1],
                    MenuEntry::Predefined(PredefinedKind::Redo(text_for(
                        language,
                        "menu.redo",
                        &[]
                    )))
                );
            } else {
                assert_eq!(
                    edit.entries[0],
                    MenuEntry::Item {
                        id: EDIT_UNDO,
                        label: text_for(language, "menu.undo", &[]),
                        accelerator: Some("CmdOrCtrl+Z"),
                    }
                );
                assert_eq!(
                    edit.entries[1],
                    MenuEntry::Item {
                        id: EDIT_REDO,
                        label: text_for(language, "menu.redo", &[]),
                        accelerator: Some("CmdOrCtrl+Shift+Z"),
                    }
                );
            }
            assert_eq!(edit.entries[2], MenuEntry::Separator);

            let view = &submenus[2];
            assert_eq!(view.title, text_for(language, "menu.view", &[]));
            assert_eq!(
                view.entries,
                vec![
                    MenuEntry::Item {
                        id: NAV_HOME,
                        label: text_for(language, "menu.home", &[]),
                        accelerator: Some("CmdOrCtrl+1"),
                    },
                    MenuEntry::Item {
                        id: NAV_HISTORY,
                        label: text_for(language, "menu.history", &[]),
                        accelerator: Some("CmdOrCtrl+2"),
                    },
                    MenuEntry::Item {
                        id: NAV_DICTIONARY,
                        label: text_for(language, "menu.dictionary", &[]),
                        accelerator: Some("CmdOrCtrl+3"),
                    },
                ]
            );

            let help = &submenus[3];
            assert_eq!(help.title, text_for(language, "menu.help", &[]));
            assert_eq!(
                help.entries[0],
                MenuEntry::Item {
                    id: OPEN_LOGS_FOLDER,
                    label: text_for(language, "menu.openLogsFolder", &[]),
                    accelerator: None,
                }
            );
        }
    }
}

#[test]
fn menu_event_dispatch_maps_every_item_id_and_ignores_tray_and_unknown_ids() {
    assert_eq!(
        action_for_menu_id(SETTINGS),
        Some(MenuAction::ToggleSettings)
    );
    assert_eq!(
        action_for_menu_id(NAV_HOME),
        Some(MenuAction::NavigatePage("home"))
    );
    assert_eq!(
        action_for_menu_id(NAV_HISTORY),
        Some(MenuAction::NavigatePage("history"))
    );
    assert_eq!(
        action_for_menu_id(NAV_DICTIONARY),
        Some(MenuAction::NavigatePage("dictionary"))
    );
    assert_eq!(
        action_for_menu_id(OPEN_LOGS_FOLDER),
        Some(MenuAction::OpenLogsFolder)
    );
    assert_eq!(
        action_for_menu_id(EDIT_UNDO),
        Some(MenuAction::EditAction("undo"))
    );
    assert_eq!(
        action_for_menu_id(EDIT_REDO),
        Some(MenuAction::EditAction("redo"))
    );
    assert_eq!(action_for_menu_id(QUIT), Some(MenuAction::Quit));
    assert_eq!(action_for_menu_id("tray-show"), None);
    assert_eq!(action_for_menu_id("unknown"), None);
}
