use std::collections::BTreeSet;

use configuration::{DesktopPlatform, ProductConfig};
use dictation_types::{
    ErrorKind, HotkeyBinding, HotkeyTriggerMode, KeyCode, Languages, ModifierKey, ShortcutId,
};
use serde_json::{Value, json};

const PRODUCT_FILE: &str = include_str!("../../../product.conf.json");

fn changed(change: impl FnOnce(&mut Value)) -> String {
    let mut file: Value = serde_json::from_str(PRODUCT_FILE).expect("JSON");
    change(&mut file["dictation"]["initialSettings"]);
    file.to_string()
}

fn rejected(change: impl FnOnce(&mut Value)) -> String {
    let err = ProductConfig::from_json(&changed(change)).expect_err("must be rejected");
    assert_eq!(err.kind, ErrorKind::Validation);
    err.to_string()
}

fn languages(spec: &str) -> Languages {
    Languages::parse(spec).expect("valid languages")
}

#[test]
fn each_desktop_platform_reads_its_own_initial_shortcuts_and_for_new_user_uses_the_current_platform()
 {
    let json = changed(|s| {
        s["hotkeys"] = json!({
            "macos": [
                {"id": "dictate", "modifiers": ["left-control"], "key": "f5", "triggerMode": "toggle-on-press"}
            ],
            "windows": [
                {"id": "dictate", "modifiers": ["right-control"], "key": null, "triggerMode": "hold-to-talk"}
            ],
            "linux": [
                {"id": "dictate", "modifiers": ["left-alt"], "key": "f6", "triggerMode": "toggle-on-press"}
            ],
            "linuxWayland": [
                {"id": "dictate", "modifiers": ["left-control", "left-alt"], "key": "space", "triggerMode": "toggle-on-press"}
            ]
        });
    });
    let product = ProductConfig::from_json(&json).unwrap();
    let initial = &product.initial_settings;

    let expected_macos = vec![HotkeyBinding::combination(
        ShortcutId::new("dictate"),
        vec![ModifierKey::LeftControl],
        KeyCode::Function(5),
        HotkeyTriggerMode::ToggleOnPress,
    )];
    let expected_windows = vec![HotkeyBinding::standalone_modifier(
        ShortcutId::new("dictate"),
        ModifierKey::RightControl,
        HotkeyTriggerMode::HoldToTalk,
    )];
    let expected_linux = vec![HotkeyBinding::combination(
        ShortcutId::new("dictate"),
        vec![ModifierKey::LeftAlt],
        KeyCode::Function(6),
        HotkeyTriggerMode::ToggleOnPress,
    )];
    let expected_wayland = vec![HotkeyBinding::combination(
        ShortcutId::new("dictate"),
        vec![ModifierKey::LeftControl, ModifierKey::LeftAlt],
        KeyCode::Space,
        HotkeyTriggerMode::ToggleOnPress,
    )];

    assert_eq!(
        initial.hotkeys.for_platform(DesktopPlatform::Macos),
        expected_macos.as_slice()
    );
    assert_eq!(
        initial.hotkeys.for_platform(DesktopPlatform::Windows),
        expected_windows.as_slice()
    );
    assert_eq!(
        initial.hotkeys.for_platform(DesktopPlatform::Linux),
        expected_linux.as_slice()
    );
    assert_eq!(
        initial.hotkeys.for_platform(DesktopPlatform::LinuxWayland),
        expected_wayland.as_slice()
    );
    assert_eq!(
        initial
            .for_new_user_on(DesktopPlatform::Macos, languages("en"))
            .hotkeys,
        expected_macos
    );
    assert_eq!(
        initial
            .for_new_user_on(DesktopPlatform::Windows, languages("en"))
            .hotkeys,
        expected_windows
    );
    assert_eq!(
        initial
            .for_new_user_on(DesktopPlatform::Linux, languages("en"))
            .hotkeys,
        expected_linux
    );
    assert_eq!(
        initial
            .for_new_user_on(DesktopPlatform::LinuxWayland, languages("en"))
            .hotkeys,
        expected_wayland
    );
    assert_eq!(
        initial.for_new_user(languages("en")).hotkeys,
        initial.hotkeys.for_current_platform()
    );
}

#[test]
fn the_shipped_product_file_defines_valid_initial_shortcuts_for_every_desktop_platform() {
    let product = ProductConfig::from_json(PRODUCT_FILE).unwrap();
    let hotkeys = &product.initial_settings.hotkeys;

    assert_eq!(
        hotkeys.for_platform(DesktopPlatform::Macos),
        &[
            HotkeyBinding::standalone_modifier(
                ShortcutId::new("dictate"),
                ModifierKey::Fn,
                HotkeyTriggerMode::ToggleOnPress,
            ),
            HotkeyBinding::modifier_combination(
                ShortcutId::new("translate"),
                vec![ModifierKey::Fn, ModifierKey::LeftShift],
                HotkeyTriggerMode::ToggleOnPress,
            ),
            HotkeyBinding::combination(
                ShortcutId::new("ask"),
                vec![ModifierKey::Fn],
                KeyCode::Space,
                HotkeyTriggerMode::ToggleOnPress,
            ),
        ]
    );
    assert_eq!(
        hotkeys.for_platform(DesktopPlatform::Windows),
        &[
            HotkeyBinding::standalone_modifier(
                ShortcutId::new("dictate"),
                ModifierKey::RightAlt,
                HotkeyTriggerMode::ToggleOnPress,
            ),
            HotkeyBinding::modifier_combination(
                ShortcutId::new("translate"),
                vec![ModifierKey::RightAlt, ModifierKey::RightShift],
                HotkeyTriggerMode::ToggleOnPress,
            ),
            HotkeyBinding::combination(
                ShortcutId::new("ask"),
                vec![ModifierKey::RightAlt],
                KeyCode::Space,
                HotkeyTriggerMode::ToggleOnPress,
            ),
        ]
    );
    assert_eq!(
        hotkeys.for_platform(DesktopPlatform::Linux),
        &[
            HotkeyBinding::standalone_modifier(
                ShortcutId::new("dictate"),
                ModifierKey::RightControl,
                HotkeyTriggerMode::ToggleOnPress,
            ),
            HotkeyBinding::modifier_combination(
                ShortcutId::new("translate"),
                vec![ModifierKey::RightControl, ModifierKey::RightShift],
                HotkeyTriggerMode::ToggleOnPress,
            ),
            HotkeyBinding::combination(
                ShortcutId::new("ask"),
                vec![ModifierKey::RightControl],
                KeyCode::Space,
                HotkeyTriggerMode::ToggleOnPress,
            ),
        ]
    );
    assert_eq!(
        hotkeys.for_platform(DesktopPlatform::LinuxWayland),
        &[
            HotkeyBinding::combination(
                ShortcutId::new("dictate"),
                vec![ModifierKey::LeftControl, ModifierKey::LeftAlt],
                KeyCode::Space,
                HotkeyTriggerMode::ToggleOnPress,
            ),
            HotkeyBinding::combination(
                ShortcutId::new("translate"),
                vec![
                    ModifierKey::LeftControl,
                    ModifierKey::LeftAlt,
                    ModifierKey::LeftShift,
                ],
                KeyCode::Space,
                HotkeyTriggerMode::ToggleOnPress,
            ),
            HotkeyBinding::combination(
                ShortcutId::new("ask"),
                vec![ModifierKey::LeftControl, ModifierKey::LeftAlt],
                KeyCode::Return,
                HotkeyTriggerMode::ToggleOnPress,
            ),
        ]
    );
    for platform in DesktopPlatform::ALL {
        let entries = hotkeys.for_platform(*platform);
        let ids: Vec<&str> = entries.iter().map(|b| b.id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["dictate", "translate", "ask"],
            "{platform:?} must define dictate, translate, and ask initial shortcuts"
        );
        let mut seen_chords = BTreeSet::new();
        for binding in entries {
            let mods: BTreeSet<ModifierKey> = binding.modifiers.iter().copied().collect();
            assert!(
                seen_chords.insert((mods, binding.key.clone())),
                "{platform:?} has colliding initial shortcuts: {entries:?}"
            );
        }
    }
    for platform in [DesktopPlatform::Windows, DesktopPlatform::Linux] {
        let entries = hotkeys.for_platform(platform);
        for binding in entries {
            assert!(
                !binding.modifiers.contains(&ModifierKey::Fn),
                "{platform:?} must not use Fn: {binding:?}"
            );
            let modes: &[HotkeyTriggerMode] = if binding.is_standalone_modifier() {
                &[
                    HotkeyTriggerMode::ToggleOnPress,
                    HotkeyTriggerMode::HoldToTalk,
                    HotkeyTriggerMode::DoubleTapToggle,
                ]
            } else {
                &[
                    HotkeyTriggerMode::ToggleOnPress,
                    HotkeyTriggerMode::HoldToTalk,
                ]
            };
            for &mode in modes {
                let mut candidate = binding.clone();
                candidate.trigger_mode = mode;
                candidate
                    .validate()
                    .unwrap_or_else(|err| panic!("{platform:?} {mode:?}: {err}"));
            }
        }
    }
    let wayland_entries = hotkeys.for_platform(DesktopPlatform::LinuxWayland);
    let mut seen_wayland_chords = BTreeSet::new();
    for binding in wayland_entries {
        assert!(
            binding.key.is_some(),
            "LinuxWayland shortcut must include a main key for portal registration: {binding:?}"
        );
        for forbidden in [
            ModifierKey::Fn,
            ModifierKey::CapsLock,
            ModifierKey::MouseSideBack,
            ModifierKey::MouseSideForward,
        ] {
            assert!(
                !binding.modifiers.contains(&forbidden),
                "LinuxWayland shortcut must not use {forbidden:?}: {binding:?}"
            );
        }
        let logical_mods: BTreeSet<&str> = binding
            .modifiers
            .iter()
            .map(|modifier| match modifier {
                ModifierKey::LeftControl | ModifierKey::RightControl => "ctrl",
                ModifierKey::LeftAlt | ModifierKey::RightAlt => "alt",
                ModifierKey::LeftShift | ModifierKey::RightShift => "shift",
                ModifierKey::LeftMeta | ModifierKey::RightMeta => "logo",
                _ => unreachable!("forbidden modifiers checked above"),
            })
            .collect();
        assert_eq!(
            logical_mods.len(),
            binding.modifiers.len(),
            "LinuxWayland shortcut must not combine both sides of one modifier: {binding:?}"
        );
        assert!(
            seen_wayland_chords.insert((logical_mods, binding.key.clone())),
            "LinuxWayland shortcuts must not collide after collapsing modifier sides: {wayland_entries:?}"
        );
        for mode in [
            HotkeyTriggerMode::ToggleOnPress,
            HotkeyTriggerMode::HoldToTalk,
        ] {
            let mut candidate = binding.clone();
            candidate.trigger_mode = mode;
            candidate
                .validate()
                .unwrap_or_else(|err| panic!("LinuxWayland {mode:?}: {err}"));
        }
    }
    assert_eq!(
        product
            .initial_settings
            .for_new_user(languages("en"))
            .hotkeys,
        hotkeys.for_current_platform()
    );
}

#[test]
fn missing_or_empty_platform_shortcuts_are_refused_naming_the_platform() {
    for platform in DesktopPlatform::ALL {
        let name = platform.as_str();

        let missing = rejected(|s| {
            s["hotkeys"].as_object_mut().unwrap().remove(name);
        });
        assert!(
            missing.contains("dictation.initialSettings"),
            "{name} missing: {missing}"
        );
        assert!(missing.contains(name), "{name} missing: {missing}");

        let null_value = rejected(|s| s["hotkeys"][name] = Value::Null);
        assert!(
            null_value.contains("dictation.initialSettings"),
            "{name} null: {null_value}"
        );
        assert!(null_value.contains(name), "{name} null: {null_value}");

        let empty = rejected(|s| s["hotkeys"][name] = json!([]));
        assert!(
            empty.contains("dictation.initialSettings"),
            "{name} empty: {empty}"
        );
        assert!(empty.contains(name), "{name} empty: {empty}");
    }
}

#[test]
fn unknown_platform_flat_list_duplicate_key_or_bad_shortcut_entries_are_refused() {
    let unknown = rejected(|s| {
        s["hotkeys"]["freebsd"] = json!([
            {"id": "dictate", "modifiers": ["right-control"], "key": null, "triggerMode": "toggle-on-press"}
        ]);
    });
    assert!(unknown.contains("freebsd"), "{unknown}");

    for wrong_shape in [
        Value::Null,
        json!([
            {"id": "dictate", "modifiers": ["fn"], "key": null, "triggerMode": "toggle-on-press"}
        ]),
        json!("fn"),
    ] {
        rejected(|s| s["hotkeys"] = wrong_shape);
    }

    let duplicate = PRODUCT_FILE.replacen(
        "\"macos\": [",
        "\"macos\": [{\"id\": \"dictate\", \"modifiers\": [\"fn\"], \"key\": null, \"triggerMode\": \"toggle-on-press\"}], \"macos\": [",
        1,
    );
    assert_ne!(duplicate, PRODUCT_FILE);
    let err = ProductConfig::from_json(&duplicate).expect_err("duplicate platform key");
    assert_eq!(err.kind, ErrorKind::Validation);

    for platform in DesktopPlatform::ALL {
        let name = platform.as_str();
        for bad in [
            json!({"id": "dictate", "modifiers": ["thumb"], "key": null, "triggerMode": "hold-to-talk"}),
            json!({"id": "dictate", "modifiers": [], "key": null, "triggerMode": "hold-to-talk"}),
            json!({"id": "dictate", "modifiers": ["left-control", "left-meta"], "key": null, "triggerMode": "double-tap-toggle"}),
            json!({"id": "dictate", "modifiers": ["left-control", "left-control"], "key": null, "triggerMode": "toggle-on-press"}),
        ] {
            let message = rejected(|s| s["hotkeys"][name] = json!([bad]));
            assert!(
                message.contains(&format!("hotkeys.{name}[0]")),
                "{name}: {message}"
            );
        }
    }

    for mode in ["toggle-on-press", "hold-to-talk"] {
        let mut parsed: Value = serde_json::from_str(PRODUCT_FILE).unwrap();
        parsed["dictation"]["initialSettings"]["hotkeys"]["windows"] = json!([
            {"id": "dictate", "modifiers": ["left-control", "left-meta"], "key": null, "triggerMode": mode}
        ]);
        let config = ProductConfig::from_json(&parsed.to_string()).unwrap();
        assert_eq!(
            config
                .initial_settings
                .hotkeys
                .for_platform(DesktopPlatform::Windows),
            &[HotkeyBinding::modifier_combination(
                ShortcutId::new("dictate"),
                vec![ModifierKey::LeftControl, ModifierKey::LeftMeta],
                mode.parse().unwrap(),
            )]
        );
    }
}
