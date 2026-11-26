use configuration::{DesktopPlatform, ProductConfig};
use dictation_types::{ErrorKind, Languages, PasteShortcut};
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
fn the_shipped_product_file_sets_platform_standard_paste_for_every_desktop_platform() {
    let product = ProductConfig::from_json(PRODUCT_FILE).unwrap();
    let paste = product.initial_settings.paste_shortcut;

    for platform in DesktopPlatform::ALL {
        assert_eq!(paste.for_platform(*platform), PasteShortcut::Standard);
        assert_eq!(
            product
                .initial_settings
                .for_new_user_on(*platform, languages("en"))
                .paste_shortcut,
            Some(PasteShortcut::Standard)
        );
    }
    assert_eq!(
        product
            .initial_settings
            .for_new_user(languages("en"))
            .paste_shortcut,
        Some(paste.for_current_platform())
    );
}

#[test]
fn each_desktop_platform_reads_its_own_initial_paste_shortcut() {
    let json = changed(|s| {
        s["pasteShortcut"] = json!({
            "macos": "standard",
            "windows": "shift-insert",
            "linux": "ctrl-shift-v",
            "linuxWayland": "shift-insert"
        });
    });
    let product = ProductConfig::from_json(&json).unwrap();
    let initial = &product.initial_settings;

    assert_eq!(
        initial.paste_shortcut.for_platform(DesktopPlatform::Macos),
        PasteShortcut::Standard
    );
    assert_eq!(
        initial
            .paste_shortcut
            .for_platform(DesktopPlatform::Windows),
        PasteShortcut::ShiftInsert
    );
    assert_eq!(
        initial.paste_shortcut.for_platform(DesktopPlatform::Linux),
        PasteShortcut::CtrlShiftV
    );
    assert_eq!(
        initial
            .paste_shortcut
            .for_platform(DesktopPlatform::LinuxWayland),
        PasteShortcut::ShiftInsert
    );
    assert_eq!(
        initial
            .for_new_user_on(DesktopPlatform::Linux, languages("ja"))
            .paste_shortcut,
        Some(PasteShortcut::CtrlShiftV)
    );
    assert_eq!(
        initial
            .for_new_user_on(DesktopPlatform::LinuxWayland, languages("ja"))
            .paste_shortcut,
        Some(PasteShortcut::ShiftInsert)
    );
    assert_eq!(
        initial.for_new_user(languages("ja")).paste_shortcut,
        Some(initial.paste_shortcut.for_current_platform())
    );
}

#[test]
fn missing_null_or_unknown_platform_paste_shortcuts_are_refused() {
    for platform in DesktopPlatform::ALL {
        let name = platform.as_str();

        let missing = rejected(|s| {
            s["pasteShortcut"].as_object_mut().unwrap().remove(name);
        });
        assert!(
            missing.contains("dictation.initialSettings"),
            "{name} missing: {missing}"
        );
        assert!(missing.contains(name), "{name} missing: {missing}");

        let null_value = rejected(|s| s["pasteShortcut"][name] = Value::Null);
        assert!(
            null_value.contains("dictation.initialSettings"),
            "{name} null: {null_value}"
        );
        assert!(null_value.contains(name), "{name} null: {null_value}");

        for bad in ["", "ctrl-v", "cmd-v", "ctrl_shift_v"] {
            let message = rejected(|s| s["pasteShortcut"][name] = json!(bad));
            assert!(
                message.contains(&format!("pasteShortcut.{name}")),
                "{name} {bad:?}: {message}"
            );
            assert!(message.contains(bad), "{name} {bad:?}: {message}");
        }
    }

    let unknown_platform = rejected(|s| s["pasteShortcut"]["freebsd"] = json!("standard"));
    assert!(unknown_platform.contains("freebsd"), "{unknown_platform}");

    for wrong_shape in [
        Value::Null,
        json!("standard"),
        json!(["standard"]),
        json!(1),
    ] {
        rejected(|s| s["pasteShortcut"] = wrong_shape);
    }

    let duplicate = PRODUCT_FILE.replacen(
        "\"macos\": \"standard\"",
        "\"macos\": \"standard\", \"macos\": \"standard\"",
        1,
    );
    assert_ne!(duplicate, PRODUCT_FILE);
    let err = ProductConfig::from_json(&duplicate).expect_err("duplicate platform key");
    assert_eq!(err.kind, ErrorKind::Validation);
}
