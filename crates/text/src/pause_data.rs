//! A character added to a list here must behave as the list says in every language that
//! writes it.

/// Commas and enumeration marks.
#[rustfmt::skip]
const COMMAS: &[char] = &[
    ',',
    '\u{FF0C}', '\u{3001}', '\u{FF64}',
    '\u{055D}', '\u{060C}', '\u{1363}',
    '\u{104A}', '\u{A9C8}',
];

/// Full stops of the scripts in [`COMMAS`].
#[rustfmt::skip]
const FULL_STOPS: &[char] = &[
    '.',
    '\u{3002}', '\u{FF0E}', '\u{FF61}',
    '\u{0589}', '\u{06D4}', '\u{0964}', '\u{1362}',
    '\u{104B}', '\u{A9C9}',
];

/// Question and exclamation marks and the ellipsis, which end a sentence as a full stop does.
#[rustfmt::skip]
const OTHER_SENTENCE_ENDS: &[char] = &[
    '!', '?', '\u{2026}',
    '\u{FF01}', '\u{FF1F}',
    '\u{037E}', '\u{061F}', '\u{1367}',
];

/// Join the parts of one word, as in a word with a prefix.
const HYPHENS: &[char] = &['-', '\u{2010}', '\u{2011}'];

pub(crate) fn is_comma(ch: char) -> bool {
    COMMAS.contains(&ch)
}

pub(crate) fn is_full_stop(ch: char) -> bool {
    FULL_STOPS.contains(&ch)
}

pub(crate) fn is_sentence_end(ch: char) -> bool {
    is_full_stop(ch) || OTHER_SENTENCE_ENDS.contains(&ch)
}

pub(crate) fn is_line_break(ch: char) -> bool {
    ch == '\n' || ch == '\r'
}

pub(crate) fn is_hyphen(ch: char) -> bool {
    HYPHENS.contains(&ch)
}
