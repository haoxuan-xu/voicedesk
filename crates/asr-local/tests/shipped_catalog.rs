use std::collections::BTreeSet;
use std::path::Path;

use asr_local::{BackendSpec, RecognitionTuning, built_in_backend_specs, capabilities_of};
use dictation_types::{Language, ModelId, ModelKind, PlatformTarget};
use model_store::ModelCatalog;

fn shipped_catalog() -> ModelCatalog {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../model-catalog.json");
    ModelCatalog::load(&path).expect("the shipped catalog is valid")
}

#[test]
fn every_shipped_speech_recognition_model_says_what_it_can_do() {
    let catalog = shipped_catalog();
    for entry in catalog.entries() {
        if entry.kind != ModelKind::Asr || entry.runs_in_cloud {
            continue;
        }
        capabilities_of(entry)
            .unwrap_or_else(|err| panic!("the entry {} is incomplete: {err}", entry.id));
    }
}

#[test]
fn every_shipped_speech_recognition_model_passes_its_backend_spec() {
    let catalog = shipped_catalog();
    let specs = built_in_backend_specs();
    for entry in catalog.entries() {
        if entry.kind != ModelKind::Asr || entry.runs_in_cloud {
            continue;
        }
        let spec = specs
            .iter()
            .find(|spec| spec.engine_id() == entry.engine)
            .unwrap_or_else(|| {
                panic!(
                    "the shipped entry {} targets unknown engine '{}'",
                    entry.id, entry.engine
                )
            });
        spec.check(entry).unwrap_or_else(|err| {
            panic!("the shipped entry {} failed spec check: {err}", entry.id)
        });
    }
}

#[test]
fn shipped_models_of_other_kinds_are_not_taken_for_speech_recognition_models() {
    let catalog = shipped_catalog();
    for entry in catalog.entries() {
        if entry.kind != ModelKind::Asr {
            assert!(capabilities_of(entry).is_err(), "{}", entry.id);
        }
    }
}

#[test]
fn shipped_offline_sherpa_models_do_not_advertise_prompt_hotwords() {
    let catalog = shipped_catalog();
    let sherpa_id = asr_local::SherpaOnnxSpec::new().engine_id();
    let sherpa_models: Vec<_> = catalog
        .entries()
        .iter()
        .filter(|entry| entry.kind == ModelKind::Asr && entry.engine == sherpa_id)
        .collect();
    assert!(!sherpa_models.is_empty());
    for entry in sherpa_models {
        let caps = capabilities_of(entry)
            .unwrap_or_else(|err| panic!("the entry {} is incomplete: {err}", entry.id));
        assert!(
            !caps.supports_hotwords,
            "{} must not advertise supportsHotwords",
            entry.id
        );
    }
}

#[test]
fn every_shipped_speech_recognition_model_has_an_execution_provider_on_each_desktop_os() {
    let catalog = shipped_catalog();
    for entry in catalog.entries() {
        if entry.kind != ModelKind::Asr || entry.runs_in_cloud {
            continue;
        }
        let desktop_oses: BTreeSet<&str> = entry
            .supported_platforms
            .iter()
            .filter_map(|platform| match platform {
                PlatformTarget::MacosArm64 | PlatformTarget::MacosX64 => Some("macos"),
                PlatformTarget::WindowsX64 | PlatformTarget::WindowsArm64 => Some("windows"),
                PlatformTarget::LinuxX64 | PlatformTarget::LinuxArm64 => Some("linux"),
                PlatformTarget::IosArm64 | PlatformTarget::AndroidArm64 => None,
            })
            .collect();
        assert!(
            !desktop_oses.is_empty(),
            "the shipped entry {} lists no desktop platform",
            entry.id
        );
        for os in desktop_oses {
            let tuning = RecognitionTuning::bundled_for_platform(os)
                .unwrap_or_else(|err| panic!("bundled config failed for {os}: {err}"));
            tuning
                .execution_provider_for(&entry.engine)
                .unwrap_or_else(|err| {
                    panic!(
                        "the shipped entry {} has no execution provider for '{}' on {os}: {err}",
                        entry.id, entry.engine
                    )
                });
        }
    }
}

#[test]
fn shipped_catalog_includes_real_local_speech_models_with_expected_languages() {
    let catalog = shipped_catalog();
    let expected = [
        ("sense-voice-small-int8", "sense-voice", 5usize),
        ("whisper-large-v3-turbo-int8", "whisper", 100usize),
        ("whisper-small-int8", "whisper", 99usize),
        ("parakeet-tdt-0.6b-v2-int8", "nemo-transducer", 1usize),
    ];
    for (id, family, lang_count) in expected {
        let entry = catalog
            .get(&ModelId::new(id))
            .unwrap_or_else(|| panic!("expected shipped local speech model '{id}'"));
        assert_eq!(entry.kind, ModelKind::Asr);
        assert!(!entry.provided_by_system);
        assert!(!entry.runs_in_cloud);
        assert_eq!(entry.engine_setting("family"), Some(family));
        assert_eq!(
            entry.supported_languages.len(),
            lang_count,
            "unexpected language count for {id}"
        );
        assert!(!entry.files.is_empty(), "{id} must have downloadable files");
    }

    let yue = Language::parse("yue").unwrap();
    let whisper_turbo = catalog
        .get(&ModelId::new("whisper-large-v3-turbo-int8"))
        .unwrap();
    let whisper_small = catalog.get(&ModelId::new("whisper-small-int8")).unwrap();
    assert!(whisper_turbo.supported_languages.contains(&yue));
    assert!(!whisper_small.supported_languages.contains(&yue));

    let parakeet = catalog
        .get(&ModelId::new("parakeet-tdt-0.6b-v2-int8"))
        .unwrap();
    assert_eq!(
        parakeet.supported_languages,
        vec![Language::parse("en").unwrap()]
    );
}
