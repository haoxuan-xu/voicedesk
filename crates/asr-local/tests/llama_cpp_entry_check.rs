//! Entries start from a complete shipped-catalog entry so required names are not repeated.

use std::path::Path;

use asr_local::model_facts::{LANGUAGE_MIXING, MAX_AUDIO_SECS};
use asr_local::{
    BackendSpec, LlamaCppSpec, built_in_backend_specs, built_in_backends, capabilities_of,
};
use dictation_types::{ErrorKind, ModelDescriptor, ModelId};
use model_store::ModelCatalog;

const CONTEXT: &str = "contextLength";
const BATCH: &str = "batchSize";
const NEW_TOKENS: &str = "maxNewTokens";
const TOKENS_PER_SEC: &str = "audioTokensPerSec";
const PROMPT: &str = "promptTokens";
const TEMPERATURE: &str = "temperature";
const GPU_LAYERS: &str = "gpuLayers";

fn spec() -> LlamaCppSpec {
    LlamaCppSpec::new()
}

fn complete_entry() -> ModelDescriptor {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../model-catalog.json");
    let catalog = ModelCatalog::load(&path).expect("the shipped catalog is valid");
    let mut entry = catalog
        .entries()
        .iter()
        .find(|entry| entry.engine == spec().engine_id())
        .expect("the shipped catalog has a model for this engine")
        .clone();
    entry.id = ModelId::new("model-a");
    entry.name = "Test model".to_owned();
    entry
}

fn with_setting(mut entry: ModelDescriptor, name: &str, value: Option<&str>) -> ModelDescriptor {
    entry.engine_settings.retain(|(n, _)| n != name);
    if let Some(value) = value {
        entry
            .engine_settings
            .push((name.to_owned(), value.to_owned()));
    }
    entry
}

fn whole_number(entry: &ModelDescriptor, name: &str) -> u64 {
    entry
        .engine_setting(name)
        .unwrap_or_else(|| panic!("the complete entry gives {name}"))
        .parse()
        .unwrap_or_else(|_| panic!("{name} is a whole number"))
}

fn with_limits(audio_secs: u64, new_tokens: u64, context: u64) -> ModelDescriptor {
    let entry = with_setting(
        complete_entry(),
        MAX_AUDIO_SECS,
        Some(&audio_secs.to_string()),
    );
    let entry = with_setting(entry, NEW_TOKENS, Some(&new_tokens.to_string()));
    let entry = with_setting(entry, CONTEXT, Some(&context.to_string()));
    let batch = whole_number(&entry, BATCH).min(context);
    with_setting(entry, BATCH, Some(&batch.to_string()))
}

fn assert_refused(what: &str, entry: &ModelDescriptor) {
    let err = spec()
        .check(entry)
        .err()
        .unwrap_or_else(|| panic!("an entry with {what} was accepted"));
    assert_eq!(err.kind, ErrorKind::Validation, "{what}: {err}");
}

#[test]
fn built_in_specs_always_include_this_engine_while_loadable_backends_follow_features() {
    let id = spec().engine_id();
    let specs = built_in_backend_specs();
    let found = specs
        .iter()
        .find(|engine| engine.engine_id() == id)
        .expect("the description list always includes this engine");
    found.check(&complete_entry()).expect("accepted");

    let has_backend = built_in_backends()
        .iter()
        .any(|backend| backend.engine_id() == id);
    assert_eq!(has_backend, cfg!(feature = "llama-cpp"));
}

#[test]
fn the_shipped_catalog_entry_satisfies_capabilities_and_spec() {
    let entry = complete_entry();
    capabilities_of(&entry).expect("valid capabilities");
    spec().check(&entry).expect("valid spec");
}

#[test]
fn the_check_does_not_depend_on_the_models_id_or_name() {
    for id in ["model-a", "model-b", "another.model_2"] {
        let mut entry = complete_entry();
        entry.id = ModelId::new(id);
        entry.name = format!("Test model {id}");
        spec().check(&entry).expect("accepted");
    }
}

#[test]
fn every_missing_named_path_is_refused() {
    let complete = complete_entry();
    assert!(!complete.named_paths.is_empty());
    for (name, _) in &complete.named_paths {
        let mut entry = complete.clone();
        entry.named_paths.retain(|(n, _)| n != name);
        let err = spec()
            .check(&entry)
            .err()
            .unwrap_or_else(|| panic!("an entry without the path '{name}' was accepted"));
        assert_eq!(err.kind, ErrorKind::Validation, "{name}: {err}");
        assert!(err.message.contains(name.as_str()), "{name}: {err}");
    }
}

#[test]
fn a_named_path_outside_the_models_folder_is_refused() {
    let complete = complete_entry();
    for (name, _) in &complete.named_paths {
        for bad in ["../outside.gguf", "/tmp/outside.gguf"] {
            let mut entry = complete.clone();
            for (n, path) in &mut entry.named_paths {
                if n == name {
                    *path = bad.to_owned();
                }
            }
            assert_refused(&format!("path '{name}' = '{bad}'"), &entry);
        }
    }
}

#[test]
fn every_missing_engine_setting_is_refused() {
    let complete = complete_entry();
    for (name, _) in &complete.engine_settings {
        let entry = with_setting(complete.clone(), name, None);
        if name == LANGUAGE_MIXING {
            assert!(capabilities_of(&entry).is_err());
            continue;
        }
        if name.starts_with("languageName.") || name == "supportsHotwords" {
            spec()
                .check(&entry)
                .expect("an optional setting may be left out");
            continue;
        }
        let err = spec()
            .check(&entry)
            .err()
            .unwrap_or_else(|| panic!("an entry without the setting '{name}' was accepted"));
        assert_eq!(err.kind, ErrorKind::Validation, "{name}: {err}");
        assert!(err.message.contains(name.as_str()), "{name}: {err}");
    }
}

#[test]
fn every_number_setting_that_is_not_a_number_is_refused() {
    let complete = complete_entry();
    for (name, value) in &complete.engine_settings {
        if value.parse::<f64>().is_err() {
            continue;
        }
        assert_refused(
            &format!("'{name}' given as words"),
            &with_setting(complete.clone(), name, Some("plenty")),
        );
    }
}

#[test]
fn limits_that_fit_exactly_are_accepted() {
    let complete = complete_entry();
    let per_sec = whole_number(&complete, TOKENS_PER_SEC);
    let prompt = whole_number(&complete, PROMPT);
    for (audio_secs, new_tokens) in [(1, 1), (10, 100), (30, 512), (7, 311)] {
        let context = audio_secs * per_sec + prompt + new_tokens;
        spec()
            .check(&with_limits(audio_secs, new_tokens, context))
            .unwrap_or_else(|err| {
                panic!("{audio_secs} s and {new_tokens} tokens in {context} were refused: {err}")
            });
        spec()
            .check(&with_limits(audio_secs, new_tokens, context + 1))
            .expect("room to spare is fine");
    }
}

#[test]
fn limits_that_do_not_fit_the_context_are_refused() {
    let complete = complete_entry();
    let per_sec = whole_number(&complete, TOKENS_PER_SEC);
    let prompt = whole_number(&complete, PROMPT);
    for (audio_secs, new_tokens) in [(1, 1), (10, 100), (30, 512), (7, 311)] {
        let context = audio_secs * per_sec + prompt + new_tokens;
        assert_refused(
            "a context one token too small",
            &with_limits(audio_secs, new_tokens, context - 1),
        );
        assert_refused(
            "audio one second too long",
            &with_limits(audio_secs + 1, new_tokens, context),
        );
        assert_refused(
            "text one token too long",
            &with_limits(audio_secs, new_tokens + 1, context),
        );
    }
}

#[test]
fn invalid_numeric_bounds_are_refused() {
    let complete = complete_entry();
    assert_refused(
        "zero maxNewTokens",
        &with_setting(complete.clone(), NEW_TOKENS, Some("0")),
    );
    assert_refused(
        "zero contextLength",
        &with_setting(complete.clone(), CONTEXT, Some("0")),
    );
    assert_refused(
        "zero batchSize",
        &with_setting(complete.clone(), BATCH, Some("0")),
    );
    let context = whole_number(&complete, CONTEXT);
    assert_refused(
        "batchSize larger than contextLength",
        &with_setting(complete.clone(), BATCH, Some(&(context + 1).to_string())),
    );
    assert_refused(
        "negative temperature",
        &with_setting(complete.clone(), TEMPERATURE, Some("-0.1")),
    );
    assert_refused(
        "NaN temperature",
        &with_setting(complete.clone(), TEMPERATURE, Some("NaN")),
    );
    assert_refused(
        "infinite temperature",
        &with_setting(complete.clone(), TEMPERATURE, Some("inf")),
    );
    assert_refused(
        "negative gpuLayers",
        &with_setting(complete.clone(), GPU_LAYERS, Some("-1")),
    );
    assert_refused(
        "gpuLayers above i32::MAX",
        &with_setting(complete.clone(), GPU_LAYERS, Some("3000000000")),
    );
    spec()
        .check(&with_setting(complete.clone(), TEMPERATURE, Some("0")))
        .expect("zero temperature means greedy decoding");
    spec()
        .check(&with_setting(complete.clone(), GPU_LAYERS, Some("0")))
        .expect("zero gpuLayers means no GPU offload");
    assert_refused(
        "supportsStreaming = true",
        &with_setting(complete.clone(), "supportsStreaming", Some("true")),
    );
    spec()
        .check(&with_setting(complete, "supportsStreaming", Some("false")))
        .expect("supportsStreaming = false is valid");
}
