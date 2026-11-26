//! The words the system shows for the app, such as why it asks for the microphone, have to be
//! there in every language the app lists, and go into the bundle.

use std::fs;
use std::path::Path;

const KEYS: &[&str] = &[
    "NSMicrophoneUsageDescription",
    "NSAudioCaptureUsageDescription",
];

fn listed_languages(plist: &str) -> Vec<String> {
    let after = plist
        .split("<key>CFBundleLocalizations</key>")
        .nth(1)
        .expect("Info.plist lists no languages");
    let array = after.split("</array>").next().unwrap_or_default();
    array
        .split("<string>")
        .skip(1)
        .filter_map(|part| part.split("</string>").next())
        .map(str::to_owned)
        .collect()
}

#[test]
fn every_listed_language_has_the_system_words_and_bundles_them() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let plist = fs::read_to_string(root.join("Info.plist")).expect("no Info.plist");
    let config = fs::read_to_string(root.join("tauri.conf.json")).expect("no tauri.conf.json");
    for key in KEYS {
        assert!(
            plist.contains(&format!("<key>{key}</key>")),
            "Info.plist has no {key}"
        );
    }
    for language in listed_languages(&plist) {
        let file = format!("locales/{language}.lproj/InfoPlist.strings");
        let words = fs::read_to_string(root.join(&file)).unwrap_or_else(|_| panic!("no {file}"));
        for key in KEYS {
            assert!(words.contains(&format!("\"{key}\"")), "{file} has no {key}");
        }
        assert!(
            config.contains(&format!("\"Resources/{language}.lproj/InfoPlist.strings\"")),
            "{file} is not put in the bundle"
        );
    }
}
