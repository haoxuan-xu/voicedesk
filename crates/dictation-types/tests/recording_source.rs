use std::collections::HashSet;

use dictation_types::{ErrorKind, RecordingSource};

#[test]
fn every_source_has_its_own_name() {
    let names: HashSet<&str> = RecordingSource::ALL
        .iter()
        .map(RecordingSource::as_str)
        .collect();
    assert_eq!(names.len(), RecordingSource::ALL.len());
    for name in names {
        assert!(!name.trim().is_empty());
        assert_eq!(name, name.trim());
    }
}

#[test]
fn the_names_are_the_ones_configuration_uses() {
    assert_eq!(RecordingSource::Microphone.as_str(), "microphone");
    assert_eq!(RecordingSource::SystemAudio.as_str(), "system-audio");
}

#[test]
fn a_source_is_displayed_by_its_name() {
    for source in RecordingSource::ALL {
        assert_eq!(source.to_string(), source.as_str());
    }
}

#[test]
fn a_name_reads_back_as_the_source_it_came_from() {
    for source in RecordingSource::ALL {
        assert_eq!(source.as_str().parse::<RecordingSource>().unwrap(), source);
        assert_eq!(
            source.to_string().parse::<RecordingSource>().unwrap(),
            source
        );
    }
}

#[test]
fn a_name_is_read_whatever_its_letter_case_or_the_space_around_it() {
    for source in RecordingSource::ALL {
        let name = source.as_str();
        for written in [
            name.to_uppercase(),
            format!("  {name}"),
            format!("{name}\n"),
        ] {
            assert_eq!(
                written.parse::<RecordingSource>().unwrap(),
                source,
                "{written:?}"
            );
        }
    }
}

#[test]
fn an_unknown_name_is_refused_and_named_in_the_error() {
    for unknown in ["", "mic", "system_audio", "system audio", "speakers"] {
        let err = unknown.parse::<RecordingSource>().expect_err(unknown);
        assert_eq!(err.kind, ErrorKind::Validation, "{unknown:?}");
        assert!(err.message.contains(unknown), "{unknown:?}: {err}");
    }
}
