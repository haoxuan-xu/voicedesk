use icu_properties::CodePointMapData;
use icu_properties::props::{EastAsianWidth, GeneralCategory, GeneralCategoryGroup};

use crate::punctuation_width::is_unspaced_letter;

/// Horizontal whitespace: tab and Unicode space separators (`Zs`, including ASCII and ideographic
/// spaces), excluding line and paragraph breaks.
fn is_horizontal_space(ch: char) -> bool {
    ch == '\t'
        || CodePointMapData::<GeneralCategory>::new().get(ch) == GeneralCategory::SpaceSeparator
}

/// Full-width or wide East Asian punctuation: Unicode punctuation (`P*`) whose East Asian Width
/// is `Fullwidth` (such as `，`, `？`, `（`) or `Wide` (such as `。`, `、`, `《`, `「`).
/// Ambiguous and narrow marks shared with spaced scripts are left out.
fn is_wide_punctuation(ch: char) -> bool {
    GeneralCategoryGroup::Punctuation.contains(CodePointMapData::<GeneralCategory>::new().get(ch))
        && matches!(
            CodePointMapData::<EastAsianWidth>::new().get(ch),
            EastAsianWidth::Fullwidth | EastAsianWidth::Wide
        )
}

/// Removes horizontal whitespace immediately preceding full-width or ideographic punctuation in
/// text that contains a letter of an unspaced script. Whitespace after punctuation, between words
/// of spaced scripts, and line breaks are left untouched.
pub fn tighten_punctuation(text: &str) -> String {
    if !text.chars().any(is_unspaced_letter) {
        return text.to_owned();
    }
    let mut tightened = String::with_capacity(text.len());
    let mut space_start: Option<usize> = None;
    for (index, ch) in text.char_indices() {
        if is_horizontal_space(ch) {
            space_start.get_or_insert(index);
            continue;
        }
        if let Some(start) = space_start.take()
            && !is_wide_punctuation(ch)
        {
            tightened.push_str(&text[start..index]);
        }
        tightened.push(ch);
    }
    if let Some(start) = space_start {
        tightened.push_str(&text[start..]);
    }
    tightened
}
