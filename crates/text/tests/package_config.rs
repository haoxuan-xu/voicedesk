use dictation_types::ErrorKind;
use serde_json::{Value, json};
use text::{BUNDLED_CONFIG, TextConfig};

fn changed(change: impl FnOnce(&mut Value)) -> String {
    let mut file: Value = serde_json::from_str(BUNDLED_CONFIG).unwrap();
    change(&mut file);
    file.to_string()
}

fn refused(change: impl FnOnce(&mut Value)) -> String {
    let err = TextConfig::from_json(&changed(change)).expect_err("must be refused");
    assert_eq!(err.kind, ErrorKind::Validation);
    err.message
}

fn entry(language: &str, word: &str, ordinary_in: &[&str]) -> Value {
    json!({ "language": language, "word": word, "ordinaryIn": ordinary_in })
}

#[test]
fn the_shipped_fillers_load_as_built_in() {
    let config = TextConfig::bundled().unwrap();
    assert!(!config.universal_fillers.is_empty());
    assert!(!config.fillers.is_empty());
    assert!(config.fillers.iter().all(|filler| filler.is_builtin));
    assert!(
        config
            .fillers
            .iter()
            .any(|filler| !filler.ordinary_in.is_empty())
    );
}

#[test]
fn a_filler_in_any_language_and_script_is_read_as_written() {
    let config = TextConfig::from_json(&changed(|f| {
        f["universalFillers"] = json!(["ммм"]);
        f["fillers"] = json!([entry("ko", "음", &[]), entry("en", "er", &["de", "nb"])]);
    }))
    .unwrap();
    assert_eq!(config.universal_fillers, ["ммм"]);
    let words: Vec<(&str, String)> = config
        .fillers
        .iter()
        .map(|f| (f.word.as_str(), f.language.code()))
        .collect();
    assert_eq!(words, [("음", "ko".to_owned()), ("er", "en".to_owned())]);
    let tags: Vec<String> = config.fillers[1]
        .ordinary_in
        .iter()
        .map(|l| l.code())
        .collect();
    assert_eq!(tags, ["de", "nb"]);
}

#[test]
fn empty_lists_take_out_no_fillers() {
    let config = TextConfig::from_json(&changed(|f| {
        f["universalFillers"] = json!([]);
        f["fillers"] = json!([]);
    }))
    .unwrap();
    assert!(config.universal_fillers.is_empty());
    assert!(config.fillers.is_empty());
}

#[test]
fn missing_unknown_and_wrongly_typed_values_are_refused() {
    for key in ["language", "word", "ordinaryIn"] {
        refused(|f| {
            f["fillers"][0].as_object_mut().unwrap().remove(key);
        });
    }
    for key in ["universalFillers", "fillers"] {
        refused(|f| {
            f.as_object_mut().unwrap().remove(key);
        });
    }
    refused(|f| f["fillers"][0]["placement"] = json!("anywhere"));
    refused(|f| f["extra"] = json!(true));
    refused(|f| f["universalFillers"] = json!("hmm"));
}

#[test]
fn a_language_tag_that_is_not_one_is_refused_naming_the_filler() {
    for bad in [entry("not a tag", "um", &[]), entry("en", "um", &["xx yy"])] {
        let message = refused(|f| f["fillers"] = json!([bad]));
        assert!(message.contains("fillers[0]"), "{message}");
    }
}
