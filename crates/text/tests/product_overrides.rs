use configuration::ProductConfig;
use dictation_types::{AppResult, ErrorKind};
use serde_json::{Value, json};
use text::TextConfig;

const PRODUCT_FILE: &str = include_str!("../../../product.conf.json");

fn read(overrides: Value) -> AppResult<TextConfig> {
    let mut file: Value = serde_json::from_str(PRODUCT_FILE).expect("JSON");
    file["dictation"]["overrides"] = overrides;
    ProductConfig::from_json(&file.to_string())?.package()
}

#[test]
fn without_overrides_the_package_runs_with_the_fillers_it_ships() {
    let bundled = TextConfig::bundled().unwrap();
    assert_eq!(read(json!({})).unwrap(), bundled);
    assert_eq!(read(json!({ "text": {} })).unwrap(), bundled);
}

#[test]
fn an_override_replaces_a_whole_list_and_leaves_the_other() {
    let config = read(json!({ "text": { "fillers": [
        { "language": "ja", "word": "えーと", "ordinaryIn": [] }
    ] } }))
    .unwrap();
    assert_eq!(config.fillers.len(), 1);
    assert_eq!(config.fillers[0].word, "えーと");
    assert_eq!(
        config.universal_fillers,
        TextConfig::bundled().unwrap().universal_fillers
    );
    let config = read(json!({ "text": { "universalFillers": [] } })).unwrap();
    assert!(config.universal_fillers.is_empty());
}

#[test]
fn an_override_the_package_cannot_run_with_is_refused() {
    let err = read(json!({ "text": { "fillers": [
        { "language": "not a tag", "word": "えーと", "ordinaryIn": [] }
    ] } }))
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Validation);
    assert!(err.message.contains("dictation.overrides.text"), "{err}");
    let err = read(json!({ "text": { "wordList": [] } })).unwrap_err();
    assert!(err.message.contains("wordList"), "{err}");
}
