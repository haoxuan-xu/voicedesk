use dictation_types::{FillerWord, Language};

use crate::mark_data::is_attached_mark;
use crate::pause_data::{is_comma, is_full_stop, is_hyphen, is_line_break, is_sentence_end};
use crate::script_data::{Spacing, spacing};

/// Takes out fillers wherever one stands as a word of its own, with a comma or full stop right
/// after it. `universal` words go whatever the language; a word of `fillers` goes only
/// when the text is in its language and in none where its spelling is an ordinary word.
/// `languages` are the languages the text is in; empty when they are not known. A capitalised
/// filler opening a sentence hands its capital to the next word when that word is all lower case.
pub fn remove_fillers(
    text: &str,
    languages: &[Language],
    universal: &[String],
    fillers: &[FillerWord],
) -> String {
    let gated = fillers
        .iter()
        .filter(|filler| is_in(languages, &filler.language))
        .filter(|filler| {
            !filler
                .ordinary_in
                .iter()
                .any(|other| is_in(languages, other))
        })
        .map(|filler| filler.word.as_str());
    let mut wanted: Vec<Pattern> = universal
        .iter()
        .map(String::as_str)
        .chain(gated)
        .filter_map(Pattern::new)
        .collect();
    wanted.sort_by_key(|pattern| std::cmp::Reverse(pattern.len));
    let longest = wanted.first().map_or(0, |pattern| pattern.len);
    let mut chars: Vec<char> = text.chars().collect();
    let mut from = 0;
    while let Some((start, end)) = first_match(&chars, &wanted, from) {
        let (rest, joined_at) = remove(&chars, start, end);
        chars = rest;
        from = run_back(&chars, joined_at, is_horizontal_space).saturating_sub(longest);
    }
    chars.into_iter().collect()
}

/// Any variant of `language` counts.
fn is_in(languages: &[Language], language: &Language) -> bool {
    languages.iter().any(|listed| listed.matches(language))
}

struct Pattern {
    /// The filler's words, compared ignoring letter case.
    words: Vec<Vec<char>>,
    len: usize,
}

impl Pattern {
    fn new(word: &str) -> Option<Self> {
        let words: Vec<Vec<char>> = word
            .split_whitespace()
            .map(|word| word.chars().collect())
            .collect();
        let len = word.trim().chars().count();
        (!words.is_empty()).then_some(Self { words, len })
    }
}

fn first_match(chars: &[char], patterns: &[Pattern], from: usize) -> Option<(usize, usize)> {
    (from..chars.len()).find_map(|start| {
        patterns
            .iter()
            .find_map(|pattern| matches_at(chars, start, pattern).map(|end| (start, end)))
    })
}

fn matches_at(chars: &[char], start: usize, pattern: &Pattern) -> Option<usize> {
    let end = spelled_at(chars, start, &pattern.words)?;
    is_whole_word(chars, start, end).then_some(end)
}

/// The end of `words` spelled from `start`, with one or more spaces between words.
fn spelled_at(chars: &[char], start: usize, words: &[Vec<char>]) -> Option<usize> {
    let mut at = start;
    for (index, word) in words.iter().enumerate() {
        if index > 0 {
            let spaces = run(chars, at, is_horizontal_space);
            if spaces == at {
                return None;
            }
            at = spaces;
        }
        let written = chars.get(at..at + word.len())?;
        if !written.iter().zip(word).all(|(a, b)| same_letter(*a, *b)) {
            return None;
        }
        at += word.len();
    }
    Some(at)
}

/// Equal ignoring letter case, as [`crate::fold_case`] compares, one letter at a time.
fn same_letter(a: char, b: char) -> bool {
    fn folded(ch: char) -> impl Iterator<Item = char> {
        let ch = if ch == '\u{0130}' { 'i' } else { ch };
        ch.to_lowercase()
            .flat_map(char::to_uppercase)
            .flat_map(char::to_lowercase)
    }
    a == b || folded(a).eq(folded(b))
}

/// Not part of a longer word: no letter, digit or attached mark of a spaced word right beside
/// it, and no hyphen leading on to one. In unspaced scripts any letter may start or end
/// a word.
fn is_whole_word(chars: &[char], start: usize, end: usize) -> bool {
    let joined = |outside: Option<char>, beyond: Option<char>, inside: char| {
        let Some(outside) = outside else {
            return false;
        };
        if is_attached_mark(outside) {
            return true;
        }
        if is_hyphen(outside) {
            return beyond.is_some_and(char::is_alphanumeric);
        }
        outside.is_alphanumeric() && !is_unspaced(outside) && !is_unspaced(inside)
    };
    let at = |index: Option<usize>| index.and_then(|i| chars.get(i)).copied();
    let left = joined(
        at(start.checked_sub(1)),
        at(start.checked_sub(2)),
        chars[start],
    );
    let right = joined(at(Some(end)), at(Some(end + 1)), chars[end - 1]);
    !left && !right
}

fn is_unspaced(ch: char) -> bool {
    matches!(spacing(ch), Spacing::None | Spacing::BetweenPhrases)
}

fn is_horizontal_space(ch: char) -> bool {
    !is_line_break(ch) && ch.is_whitespace()
}

/// The index after the run of characters from `from` that satisfy `test`.
fn run(chars: &[char], from: usize, test: impl Fn(char) -> bool) -> usize {
    let mut at = from;
    while chars.get(at).is_some_and(|ch| test(*ch)) {
        at += 1;
    }
    at
}

/// The index where the run of characters ending at `to` that satisfy `test` starts.
fn run_back(chars: &[char], to: usize, test: impl Fn(char) -> bool) -> usize {
    let mut at = to;
    while at > 0 && test(chars[at - 1]) {
        at -= 1;
    }
    at
}

/// Takes out `start..end` with a comma or full stop right after it, then joins what is on
/// either side. A full stop taken out replaces a comma ending the left side, so the sentence
/// still ends. Returns the text and where the two sides now meet.
fn remove(chars: &[char], start: usize, end: usize) -> (Vec<char>, usize) {
    let (cut_end, full_stop) = match chars.get(end) {
        Some(&ch) if is_full_stop(ch) => (end + 1, Some(ch)),
        Some(&ch) if is_comma(ch) => (end + 1, None),
        _ => (end, None),
    };
    let left_end = run_back(chars, start, is_horizontal_space);
    let right_start = run(chars, cut_end, is_horizontal_space);
    let left = &chars[..left_end];
    let right = &chars[right_start..];
    let mut joined: Vec<char> = left.to_vec();
    if let (Some(stop), Some(last)) = (full_stop, joined.last_mut())
        && is_comma(*last)
    {
        *last = stop;
    }
    let had = chars[left_end..start]
        .first()
        .or(chars[cut_end..right_start].first());
    if let (Some(&last), Some(&first), Some(&space)) = (left.last(), right.first(), had)
        && !(written_without_spaces(last) && written_without_spaces(first))
    {
        joined.push(space);
    }
    let joined_at = joined.len();
    let opens_sentence = chars[..run_back(chars, start, char::is_whitespace)]
        .last()
        .is_none_or(|ch| is_sentence_end(*ch));
    let first_letter = right.iter().position(|ch| ch.is_alphanumeric());
    let all_lower = |at: usize| {
        !right[at..]
            .iter()
            .take_while(|ch| ch.is_alphanumeric())
            .any(|ch| ch.is_uppercase())
    };
    match first_letter {
        Some(at) if opens_sentence && chars[start].is_uppercase() && all_lower(at) => {
            joined.extend_from_slice(&right[..at]);
            joined.extend(right[at].to_uppercase());
            joined.extend_from_slice(&right[at + 1..]);
        }
        _ => joined.extend_from_slice(right),
    }
    (joined, joined_at)
}

fn written_without_spaces(ch: char) -> bool {
    spacing(ch) == Spacing::None
}
