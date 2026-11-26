use dictation_types::{
    CandidateId, ErrorKind, HistoryId, Language, LearningObservation, LearningSource,
    LearningStatus,
};

#[test]
fn learning_source_and_status_round_trip_case_insensitively() {
    for source in LearningSource::ALL {
        let parsed: LearningSource = source.as_str().to_ascii_uppercase().parse().unwrap();
        assert_eq!(parsed, source);
        assert_eq!(source.to_string(), source.as_str());
    }
    for status in LearningStatus::ALL {
        let parsed: LearningStatus = status.as_str().to_ascii_uppercase().parse().unwrap();
        assert_eq!(parsed, status);
        assert_eq!(status.to_string(), status.as_str());
    }
    assert_eq!(
        "unknown".parse::<LearningSource>().unwrap_err().kind,
        ErrorKind::Validation
    );
    assert_eq!(
        "unknown".parse::<LearningStatus>().unwrap_err().kind,
        ErrorKind::Validation
    );
    assert!(CandidateId::try_new("  ").is_err());
    assert_eq!(CandidateId::try_new(" cand-1 ").unwrap().as_str(), "cand-1");
}

#[test]
fn learning_observation_rejects_invalid_inputs() {
    let valid = LearningObservation {
        misheard: "kubernetis".to_owned(),
        canonical: "Kubernetes".to_owned(),
        language: Some(Language::parse("en").unwrap()),
        source: LearningSource::LlmCorrection,
        weight: 1,
        min_occurrences: 3,
        min_distinct_days: 2,
        observed_at_ms: 1_000,
        history_id: Some(HistoryId::new("h-1")),
    };
    assert!(valid.validate().is_ok());

    let mut blank_misheard = valid.clone();
    blank_misheard.misheard = "   ".to_owned();
    assert_eq!(
        blank_misheard.validate().unwrap_err().kind,
        ErrorKind::Validation
    );

    let mut blank_canonical = valid.clone();
    blank_canonical.canonical = "".to_owned();
    assert_eq!(
        blank_canonical.validate().unwrap_err().kind,
        ErrorKind::Validation
    );

    let mut identical = valid.clone();
    identical.misheard = "Kubernetes".to_owned();
    assert_eq!(
        identical.validate().unwrap_err().kind,
        ErrorKind::Validation
    );

    let mut zero_weight = valid.clone();
    zero_weight.weight = 0;
    assert_eq!(
        zero_weight.validate().unwrap_err().kind,
        ErrorKind::Validation
    );

    let mut zero_min = valid.clone();
    zero_min.min_occurrences = 0;
    assert_eq!(zero_min.validate().unwrap_err().kind, ErrorKind::Validation);

    let mut zero_days = valid;
    zero_days.min_distinct_days = 0;
    assert_eq!(
        zero_days.validate().unwrap_err().kind,
        ErrorKind::Validation
    );
}
