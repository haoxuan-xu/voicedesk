use dictation_types::{AsrOptions, ChineseScript, Term, TranscriptSegment};

use crate::FillerLists;
use crate::filler_languages::filler_languages;

/// `before` with `text` joined after it as segments are joined, and the part that follows
/// `before`; nothing when `text` is empty.
pub(crate) fn following(before: &str, text: &str) -> (String, String) {
    if text.is_empty() {
        return (before.to_owned(), String::new());
    }
    let joined = text::join_segment_texts(&[segment(before), segment(text)]);
    let next = joined[before.len()..].to_owned();
    (joined, next)
}

fn segment(text: &str) -> TranscriptSegment {
    TranscriptSegment {
        text: text.to_owned(),
        start_ms: 0,
        end_ms: 0,
        language: None,
        confidence: None,
        is_final: true,
    }
}

/// The text of `segments`, each recognised piece on its own with fillers taken out when asked,
/// its clause marks fitted to its words, its Chinese in the chosen script, and dictionary terms
/// restored, then joined and trimmed. Piece by piece, so text inserted while speaking matches the
/// text kept at the end.
pub(crate) fn clean(
    segments: &[TranscriptSegment],
    recognition: &AsrOptions,
    fillers: Option<&FillerLists>,
    chinese_script: Option<ChineseScript>,
    terms: &[Term],
) -> String {
    let cleaned = clean_segments(segments, recognition, fillers, chinese_script, terms);
    text::join_segment_texts(&cleaned).trim().to_owned()
}

pub(crate) fn clean_segments(
    segments: &[TranscriptSegment],
    recognition: &AsrOptions,
    fillers: Option<&FillerLists>,
    chinese_script: Option<ChineseScript>,
    terms: &[Term],
) -> Vec<TranscriptSegment> {
    segments
        .iter()
        .map(|segment| TranscriptSegment {
            text: clean_piece(segment, recognition, fillers, chinese_script, terms),
            ..segment.clone()
        })
        .collect()
}

fn clean_piece(
    segment: &TranscriptSegment,
    recognition: &AsrOptions,
    fillers: Option<&FillerLists>,
    chinese_script: Option<ChineseScript>,
    terms: &[Term],
) -> String {
    let text = match fillers {
        Some(fillers) => text::remove_fillers(
            &segment.text,
            &filler_languages(segment.language.as_ref(), &recognition.languages),
            &fillers.universal,
            &fillers.words,
        ),
        None => segment.text.clone(),
    };
    let text = text::fit_punctuation(&text);
    let text = text::tighten_punctuation(&text);
    let text = match chinese_script {
        Some(script) => text::write_chinese(&text, script, &recognition.languages),
        None => text,
    };
    let text = text::restore_terms(&text, terms);
    text.trim().to_owned()
}
