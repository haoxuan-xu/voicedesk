use std::sync::LazyLock;

use icu_normalizer::ComposingNormalizerBorrowed;
use icu_properties::props::{EastAsianWidth, LineBreak, Script, SentenceTerminal};
use icu_properties::script::ScriptWithExtensions;
use icu_properties::{CodePointMapData, CodePointSetData};

use crate::punctuation_data as punctuation;

/// The two clause marks with no compatibility mapping to a spaced script's mark: Chinese writes
/// them for a full stop and a list comma.
const IDEOGRAPHIC_MARKS: &[(char, char)] = &[('\u{3002}', '.'), ('\u{3001}', ',')];

/// Scripts that end sentences with marks of their own: those named by the script extensions of
/// any sentence terminal in the Unicode character database. Terminals shared with Han are left
/// out: their extensions also name scripts that space their words and take the spaced scripts'
/// marks, as Hangul does.
static OWN_MARK_SCRIPTS: LazyLock<Vec<Script>> = LazyLock::new(|| {
    let scripts = ScriptWithExtensions::new();
    let mut found = Vec::new();
    for range in CodePointSetData::new::<SentenceTerminal>().iter_ranges() {
        for ch in range.filter_map(char::from_u32) {
            let extensions = scripts.get_script_extensions_val(ch);
            if extensions.contains(&Script::Han) {
                continue;
            }
            for script in extensions.iter() {
                if script != Script::Common
                    && script != Script::Inherited
                    && !found.contains(&script)
                {
                    found.push(script);
                }
            }
        }
    }
    found
});

/// The spaced script's mark for a full-width clause mark: its compatibility mapping, or the
/// mark of the two above.
fn half_width(ch: char) -> Option<char> {
    if let Some((_, half)) = IDEOGRAPHIC_MARKS.iter().find(|(full, _)| *full == ch) {
        return Some(*half);
    }
    if CodePointMapData::<EastAsianWidth>::new().get(ch) != EastAsianWidth::Fullwidth {
        return None;
    }
    let text = ch.to_string();
    let mapped = ComposingNormalizerBorrowed::new_nfkc().normalize(&text);
    let mut chars = mapped.chars();
    match (chars.next(), chars.next()) {
        (Some(half), None) if half.is_ascii_punctuation() => Some(half),
        _ => None,
    }
}

/// Whether `ch` is a letter of a script written without spaces between words, which Unicode line
/// breaking tells by its ideographic, Japanese-starter and complex-context classes.
pub(crate) fn is_unspaced_letter(ch: char) -> bool {
    ch.is_alphanumeric()
        && matches!(
            CodePointMapData::<LineBreak>::new().get(ch),
            LineBreak::Ideographic
                | LineBreak::ConditionalJapaneseStarter
                | LineBreak::ComplexContext
        )
}

/// Whether `ch` is a letter of a script whose text keeps full-width marks: one written without
/// spaces between words, or one with sentence marks of its own.
fn keeps_its_marks(ch: char) -> bool {
    is_unspaced_letter(ch)
        || (ch.is_alphanumeric()
            && OWN_MARK_SCRIPTS.contains(&ScriptWithExtensions::new().get_script_val(ch)))
}

/// Gives one recognised piece of text the marks of its writing: text with any letter of a script
/// that keeps full-width marks stays as it is, even around words of another script; text without
/// one takes the spaced scripts' marks. A clause ending is followed by a space when a letter, an
/// opening bracket, or a digit not following another digit comes next; other marks, and a clause
/// ending between digits as in a time, take none. A model that writes scripts of both kinds may
/// end speech in a spaced script with full-width marks.
pub fn fit_punctuation(text: &str) -> String {
    if text.chars().any(keeps_its_marks) {
        return text.to_owned();
    }
    let mut fitted = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        let Some(half) = half_width(ch) else {
            fitted.push(ch);
            continue;
        };
        let after_digit = fitted.chars().next_back().is_some_and(char::is_numeric);
        fitted.push(half);
        if punctuation::is_clause_ending(half)
            && chars.peek().is_some_and(|next| {
                next.is_alphabetic()
                    || punctuation::is_opener(*next)
                    || (next.is_numeric() && !after_digit)
            })
        {
            fitted.push(' ');
        }
    }
    fitted
}
