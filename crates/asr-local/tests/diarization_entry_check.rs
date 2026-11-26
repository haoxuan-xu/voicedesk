//! Catalog entry validation for speaker diarization; runs without engine features enabled.

use std::path::Path;

use asr_local::SherpaOnnxDiarizationSpec;
use dictation_types::{ErrorKind, ModelDescriptor, ModelId, ModelKind, ProviderId};
use model_store::ModelCatalog;

const SEGMENTATION_FAMILY: &str = "segmentationFamily";
const SAMPLE_RATE_HZ: &str = "sampleRateHz";
const WINDOW_SHIFT_RATIO: &str = "windowShiftRatio";

fn spec() -> SherpaOnnxDiarizationSpec {
    SherpaOnnxDiarizationSpec::new()
}

fn evaluation_entry() -> ModelDescriptor {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../evaluation-models.json");
    let catalog = ModelCatalog::load(&path).expect("the evaluation catalog is valid");
    catalog
        .entries()
        .iter()
        .find(|entry| entry.kind == ModelKind::Diarization && entry.engine == spec().engine_id())
        .expect("the evaluation catalog has a diarization model for this engine")
        .clone()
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

fn with_named_path(mut entry: ModelDescriptor, name: &str, value: Option<&str>) -> ModelDescriptor {
    entry.named_paths.retain(|(n, _)| n != name);
    if let Some(value) = value {
        entry.named_paths.push((name.to_owned(), value.to_owned()));
    }
    entry
}

#[test]
fn evaluation_diarization_entry_passes_check_independent_of_id() {
    for id in ["diarizer-a", "diarizer.2", "custom_diarizer"] {
        let mut entry = evaluation_entry();
        entry.id = ModelId::new(id);
        entry.name = format!("Test diarizer {id}");
        spec().check(&entry).expect("valid entry must be accepted");
    }
}

#[test]
fn every_missing_named_path_is_refused() {
    let complete = evaluation_entry();
    assert!(!complete.named_paths.is_empty());
    for (name, _) in &complete.named_paths {
        let entry = with_named_path(complete.clone(), name, None);
        let err = spec()
            .check(&entry)
            .err()
            .unwrap_or_else(|| panic!("an entry without path '{name}' was accepted"));
        assert_eq!(err.kind, ErrorKind::Validation, "{name}: {err}");
        assert!(err.message.contains(name.as_str()), "{name}: {err}");
    }
}

#[test]
fn named_paths_escaping_the_model_folder_are_refused() {
    let complete = evaluation_entry();
    for (name, _) in &complete.named_paths {
        for bad in ["../outside.onnx", "/abs/model.onnx", "", "sub/../a.onnx"] {
            let entry = with_named_path(complete.clone(), name, Some(bad));
            let err = spec()
                .check(&entry)
                .err()
                .unwrap_or_else(|| panic!("path '{name}' = '{bad}' was accepted"));
            assert_eq!(err.kind, ErrorKind::Validation, "{name}={bad:?}: {err}");
        }
    }
}

#[test]
fn every_missing_engine_setting_is_refused() {
    let complete = evaluation_entry();
    assert!(!complete.engine_settings.is_empty());
    for (name, _) in &complete.engine_settings {
        let entry = with_setting(complete.clone(), name, None);
        let err = spec()
            .check(&entry)
            .err()
            .unwrap_or_else(|| panic!("an entry without setting '{name}' was accepted"));
        assert_eq!(err.kind, ErrorKind::Validation, "{name}: {err}");
        assert!(err.message.contains(name.as_str()), "{name}: {err}");
    }
}

#[test]
fn unknown_segmentation_family_is_refused_as_unsupported() {
    for family in ["other-family", "", "  "] {
        let entry = with_setting(evaluation_entry(), SEGMENTATION_FAMILY, Some(family));
        let err = spec().check(&entry).expect_err("unknown family must fail");
        assert_eq!(err.kind, ErrorKind::Unsupported, "{family:?}: {err}");
        assert!(
            err.message.contains(&format!("'{}'", family.trim())),
            "{err}"
        );
    }
}

#[test]
fn invalid_numeric_settings_are_refused() {
    let complete = evaluation_entry();
    for bad_rate in ["0", "-16000", "abc", "16000.5", "4000000000"] {
        let entry = with_setting(complete.clone(), SAMPLE_RATE_HZ, Some(bad_rate));
        let err = spec().check(&entry).expect_err("invalid sample rate");
        assert_eq!(err.kind, ErrorKind::Validation, "{bad_rate}: {err}");
    }
    for bad_ratio in ["0", "0.0", "-0.1", "1.01", "2.0", "NaN", "inf", "fast"] {
        let entry = with_setting(complete.clone(), WINDOW_SHIFT_RATIO, Some(bad_ratio));
        let err = spec()
            .check(&entry)
            .expect_err("invalid window shift ratio");
        assert_eq!(err.kind, ErrorKind::Validation, "{bad_ratio}: {err}");
    }
    let edge = with_setting(complete, WINDOW_SHIFT_RATIO, Some("1.0"));
    spec().check(&edge).expect("ratio 1.0 must be accepted");
}

#[test]
fn entries_of_other_kinds_or_engines_are_refused() {
    for kind in [ModelKind::Asr, ModelKind::Llm, ModelKind::Vad] {
        let mut entry = evaluation_entry();
        entry.kind = kind;
        let err = spec().check(&entry).expect_err("wrong kind must fail");
        assert_eq!(err.kind, ErrorKind::Validation, "{kind:?}: {err}");
    }

    let mut wrong_engine = evaluation_entry();
    wrong_engine.engine = ProviderId::new("other-engine");
    let err = spec()
        .check(&wrong_engine)
        .expect_err("wrong engine must fail");
    assert_eq!(err.kind, ErrorKind::Validation, "{err}");
}
