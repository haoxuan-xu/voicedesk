mod support;

use dictation_types::TranscriptSegment;
use support::{from_segments, langs, seg};

#[test]
fn a_transcript_built_from_segments_has_their_joined_text() {
    let built = from_segments(vec![seg("hello"), seg("world")], "en");
    assert_eq!(built.raw_text, "hello world");
    assert_eq!(built.effective_text(), "hello world");
    assert_eq!(built.segments.len(), 2);

    let chinese = from_segments(vec![seg("今天"), seg("天气"), seg("很好")], "zh+en");
    assert_eq!(chinese.raw_text, "今天天气很好");

    let russian_korean = from_segments(vec![seg("привет"), seg("мир"), seg("안녕하세요")], "ru+ko");
    assert_eq!(russian_korean.raw_text, "привет мир 안녕하세요");
}

#[test]
fn a_transcript_built_from_segments_lasts_until_the_latest_segment_end() {
    let segments = vec![
        TranscriptSegment::new("bom", 0, 400).unwrap(),
        TranscriptSegment::new("dia", 400, 2_750).unwrap(),
        TranscriptSegment::new("a todos", 900, 1_800).unwrap(),
    ];
    assert_eq!(from_segments(segments, "pt").audio_duration_ms, 2_750);
    assert_eq!(from_segments(Vec::new(), "pt").audio_duration_ms, 0);
}

#[test]
fn a_transcript_is_partial_while_any_segment_is_not_final() {
    let done = from_segments(vec![seg("bom"), seg("dia")], "pt");
    assert!(!done.is_partial);

    let pending = from_segments(vec![seg("bom"), seg("dia").with_final(false)], "pt");
    assert!(pending.is_partial);
}

#[test]
fn a_transcript_built_from_segments_keeps_the_languages_the_caller_supplied() {
    assert_eq!(
        from_segments(vec![seg("x")], "ru+ko+fr").languages,
        langs("ru+ko+fr")
    );
}

#[test]
fn an_empty_result_stays_empty_for_a_transcript_built_from_segments() {
    let emptied = from_segments(vec![seg("euh"), seg("ben")], "fr+en").with_final_text("");
    assert_eq!(emptied.effective_text(), "");
}
