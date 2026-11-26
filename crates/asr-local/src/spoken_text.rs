/// Where the model's own notes end and what was said begins, in the model's output.
#[cfg_attr(not(feature = "llama-cpp"), allow(dead_code))]
pub(crate) const TEXT_TAG: &str = "<asr_text>";
/// The note the model writes for audio in which nobody spoke.
const NO_LANGUAGE: &str = "language none";

/// What was said, from a model's output. The engine takes the notes off output written as the
/// model's format asks, "language X<asr_text>text"; the model sometimes leaves out the
/// language, and the tag then reaches the text. As the model's own parser does: whatever follows
/// the first tag is the text, a note of no language with nothing after the tag is silence, and
/// output without a tag is all text.
pub fn spoken_text(output: &str) -> String {
    let Some((notes, text)) = output.split_once(TEXT_TAG) else {
        return output.trim().to_owned();
    };
    let text = text.trim();
    if text.is_empty() && notes.to_lowercase().contains(NO_LANGUAGE) {
        return String::new();
    }
    text.to_owned()
}
