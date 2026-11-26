#![allow(dead_code)]

use dictation_types::{Language, Languages, Transcript, TranscriptId, TranscriptSegment};

pub fn lang(tag: &str) -> Language {
    Language::parse(tag).unwrap_or_else(|e| panic!("'{tag}' should be a valid tag: {e}"))
}

pub fn langs(spec: &str) -> Languages {
    Languages::parse(spec).unwrap_or_else(|e| panic!("'{spec}' should be a valid list: {e}"))
}

pub fn seg(text: &str) -> TranscriptSegment {
    TranscriptSegment::new(text, 0, 0).unwrap()
}

pub fn transcript(text: &str, spec: &str) -> Transcript {
    Transcript::new(TranscriptId::new("t-1"), text, langs(spec))
}

pub fn from_segments(segments: Vec<TranscriptSegment>, spec: &str) -> Transcript {
    text::transcript_from_segments(TranscriptId::new("t-1"), segments, langs(spec))
}
