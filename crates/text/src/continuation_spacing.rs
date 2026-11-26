use crate::mark_data::{is_attached_mark, is_joiner};
use crate::punctuation_data::is_clause_ending;
use crate::script_data::{Spacing, spacing};

/// Scripts that separate words or phrases with spaces, excluding unspaced scripts (such as Han,
/// Kana, and fullwidth forms) and neighbour-dependent blocks (such as CJK ideographic marks).
fn uses_spaces(ch: char) -> bool {
    matches!(spacing(ch), Spacing::BetweenWords | Spacing::BetweenPhrases)
}

/// Trailing character of an inserted utterance used to decide whether the next utterance needs a
/// leading space. Trailing whitespace and joiners stay as-is so they suppress extra spacing;
/// trailing combining/attached marks resolve to their base character.
pub fn last_insertion_char(text: &str) -> Option<char> {
    let last = text.chars().next_back()?;
    if last.is_whitespace() || is_joiner(last) {
        return Some(last);
    }
    text.chars().rev().find(|ch| !is_attached_mark(*ch))
}

/// Whether `next` needs a single leading ASCII space when inserted directly after a prior
/// insertion ending with `previous_last`.
///
/// Decided by writing-system spacing and character class rather than hard-coding any language:
/// `previous_last` must be a spaced-script alphanumeric character or spaced-script clause-ending
/// mark, and `next` must begin with a spaced-script alphanumeric character.
pub fn needs_leading_space(previous_last: char, next: &str) -> bool {
    if previous_last.is_whitespace() {
        return false;
    }
    let Some(first) = next.chars().next() else {
        return false;
    };
    if first.is_whitespace() {
        return false;
    }
    if !(first.is_alphanumeric() && uses_spaces(first)) {
        return false;
    }
    uses_spaces(previous_last)
        && (previous_last.is_alphanumeric() || is_clause_ending(previous_last))
}
