use dictation_types::{DiarizationOptions, ErrorKind, SpeakerSegment};

#[test]
fn speaker_segment_rejects_end_before_start() {
    let err = SpeakerSegment::new(1_500, 1_499, 0).expect_err("end before start");
    assert_eq!(err.kind, ErrorKind::Validation);
}

#[test]
fn speaker_segment_accepts_zero_and_positive_durations() {
    let empty = SpeakerSegment::new(2_000, 2_000, 0).expect("zero length is valid");
    assert_eq!(empty.duration_ms(), 0);
    assert_eq!(empty.speaker, 0);

    let span = SpeakerSegment::new(1_250, 4_750, 2).expect("positive length is valid");
    assert_eq!(span.start_ms, 1_250);
    assert_eq!(span.end_ms, 4_750);
    assert_eq!(span.duration_ms(), 3_500);
    assert_eq!(span.speaker, 2);
}

#[test]
fn diarization_options_default_has_no_speaker_count_hint() {
    let opts = DiarizationOptions::new();
    assert_eq!(opts.speaker_count_hint, None);
    opts.validate().expect("no hint is valid");
}

#[test]
fn diarization_options_rejects_zero_speaker_count_hint() {
    let opts = DiarizationOptions::new().with_speaker_count_hint(0);
    let err = opts.validate().expect_err("zero hint must fail");
    assert_eq!(err.kind, ErrorKind::Validation);
}

#[test]
fn diarization_options_accepts_positive_speaker_count_hints() {
    for count in [1, 2, 10] {
        let opts = DiarizationOptions::new().with_speaker_count_hint(count);
        assert_eq!(opts.speaker_count_hint, Some(count));
        opts.validate().expect("positive hint is valid");
    }
}
