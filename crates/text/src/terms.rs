use std::cmp::Reverse;
use std::collections::HashMap;
use std::iter::once;

use dictation_types::Term;

use crate::case::restore_spelling;
use crate::mark_data::is_attached_mark;
use crate::pause_data::{is_hyphen, is_line_break};
use crate::script_data::{Spacing, spacing};

#[path = "terms_boundaries.rs"]
mod boundaries;

use boundaries::Segmentation;

/// Rewrites every occurrence of an enabled term or any of its aliases in `text` to the term's
/// canonical spelling using [`restore_spelling`].
///
/// Works for any language and script without splitting on whitespace: spaced scripts require
/// whole-word boundaries so words inside other words are left alone; aliases with unspaced edges
/// require word boundaries on those edges so short aliases do not rewrite unrelated cross-word
/// substrings, while a term's own canonical spelling stays exempt so it always shields itself from
/// equal-length aliases. Longest match wins at each position (with canonical spellings beating
/// equal-length aliases) in a single left-to-right pass, so canonical output is never rewritten a
/// second time.
pub fn restore_terms(text: &str, terms: &[Term]) -> String {
    if text.is_empty() || terms.is_empty() {
        return text.to_owned();
    }
    let (buckets, needs_word_boundaries) = build_patterns(terms);
    if buckets.is_empty() {
        return text.to_owned();
    }

    let orig: Vec<char> = text.chars().collect();
    let (folded, folded_start) = fold_with_offsets(&orig);
    let segmentation = needs_word_boundaries.then(|| Segmentation::new(text, &orig));
    let mut out = String::with_capacity(text.len());
    let mut at = 0;

    while at < orig.len() {
        let Some(&first) = folded.get(folded_start[at]) else {
            out.push(orig[at]);
            at += 1;
            continue;
        };
        let matched = buckets.get(&first).and_then(|patterns| {
            patterns.iter().find_map(|pattern| {
                let end = match_pattern(&orig, &folded, &folded_start, at, pattern)?;
                if !is_whole_word(&orig, at, end) {
                    return None;
                }
                if !pattern.is_canonical
                    && let Some(segmentation) = segmentation.as_ref()
                    && !segmentation.aligns_alias(&orig, at, end)
                {
                    return None;
                }
                let canonical = resolve_canonical(pattern.term, &orig[at..end])?;
                Some((end, canonical))
            })
        });
        if let Some((end, canonical)) = matched {
            out.push_str(canonical);
            at = end;
        } else {
            out.push(orig[at]);
            at += 1;
        }
    }
    out
}

struct Pattern<'a> {
    term: &'a Term,
    /// Whitespace-separated parts of the pattern, each case-folded per character.
    parts: Vec<Vec<char>>,
    /// Total folded character count (including single spaces between parts) for longest-first
    /// ordering.
    folded_len: usize,
    /// True for a term's own canonical spelling so it beats an equal-length alias on another term
    /// regardless of list order.
    is_canonical: bool,
    /// Original order index so remaining ties are broken deterministically.
    order: usize,
}

fn build_patterns(terms: &[Term]) -> (HashMap<char, Vec<Pattern<'_>>>, bool) {
    let mut buckets: HashMap<char, Vec<Pattern<'_>>> = HashMap::new();
    let mut needs_word_boundaries = false;
    let mut order = 0usize;
    for term in terms.iter().filter(|term| term.enabled) {
        let sources = once((true, term.canonical.as_str()))
            .chain(term.aliases.iter().map(|alias| (false, alias.as_str())));
        for (is_canonical, raw) in sources {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                continue;
            }
            let parts: Vec<Vec<char>> = trimmed
                .split_whitespace()
                .map(|part| part.chars().flat_map(fold_char).collect())
                .filter(|part: &Vec<char>| !part.is_empty())
                .collect();
            let Some(&first) = parts.first().and_then(|part| part.first()) else {
                continue;
            };
            if !is_canonical && has_unspaced_edge(trimmed) {
                needs_word_boundaries = true;
            }
            let spaces = parts.len().saturating_sub(1);
            let folded_len = parts.iter().map(Vec::len).sum::<usize>() + spaces;
            buckets.entry(first).or_default().push(Pattern {
                term,
                parts,
                folded_len,
                is_canonical,
                order,
            });
            order += 1;
        }
    }
    for patterns in buckets.values_mut() {
        patterns.sort_by_key(|pattern| {
            (
                Reverse(pattern.folded_len),
                Reverse(pattern.is_canonical),
                pattern.order,
            )
        });
    }
    (buckets, needs_word_boundaries)
}

/// Folds each character individually while matching [`crate::fold_case`]'s rules (including Turkish
/// dotted `İ`, German `ß`/`ẞ`, and Greek final/medial sigma).
fn fold_char(ch: char) -> impl Iterator<Item = char> {
    let ch = if ch == '\u{0130}' { 'i' } else { ch };
    ch.to_lowercase()
        .flat_map(char::to_uppercase)
        .flat_map(char::to_lowercase)
}

/// Returns the folded character sequence for `orig` together with the folded start offset for each
/// original character index (plus a sentinel end offset at `orig.len()`).
fn fold_with_offsets(orig: &[char]) -> (Vec<char>, Vec<usize>) {
    let mut folded = Vec::with_capacity(orig.len());
    let mut starts = Vec::with_capacity(orig.len() + 1);
    for &ch in orig {
        starts.push(folded.len());
        folded.extend(fold_char(ch));
    }
    starts.push(folded.len());
    (folded, starts)
}

fn match_pattern(
    orig: &[char],
    folded: &[char],
    folded_start: &[usize],
    start: usize,
    pattern: &Pattern<'_>,
) -> Option<usize> {
    let mut at = start;
    for (index, part) in pattern.parts.iter().enumerate() {
        if index > 0 {
            let after_spaces = run_horizontal_spaces(orig, at);
            if after_spaces == at {
                return None;
            }
            at = after_spaces;
        }
        at = match_folded_part(folded, folded_start, at, part)?;
    }
    Some(at)
}

fn match_folded_part(
    folded: &[char],
    folded_start: &[usize],
    orig_start: usize,
    part: &[char],
) -> Option<usize> {
    let f_start = *folded_start.get(orig_start)?;
    let f_end = f_start.checked_add(part.len())?;
    if folded.get(f_start..f_end)? != part {
        return None;
    }
    folded_start[orig_start..]
        .binary_search(&f_end)
        .ok()
        .map(|offset| orig_start + offset)
}

fn resolve_canonical<'a>(term: &'a Term, matched: &[char]) -> Option<&'a str> {
    let raw: String = matched.iter().collect();
    if let Some(canonical) = restore_spelling(term, &raw) {
        return Some(canonical);
    }
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    restore_spelling(term, &collapsed)
}

fn is_whole_word(chars: &[char], start: usize, end: usize) -> bool {
    let joined = |outside: Option<char>, beyond: Option<char>, inside: char| {
        let Some(outside) = outside else {
            return false;
        };
        if is_attached_mark(outside) {
            return true;
        }
        if is_hyphen(outside) {
            return !is_unspaced(inside)
                && beyond.is_some_and(|ch| ch.is_alphanumeric() && !is_unspaced(ch));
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

fn has_unspaced_edge(text: &str) -> bool {
    text.chars().next().is_some_and(is_unspaced)
        || text.chars().next_back().is_some_and(is_unspaced)
}

pub(super) fn is_unspaced(ch: char) -> bool {
    matches!(spacing(ch), Spacing::None | Spacing::BetweenPhrases)
}

fn is_horizontal_space(ch: char) -> bool {
    !is_line_break(ch) && ch.is_whitespace()
}

fn run_horizontal_spaces(chars: &[char], from: usize) -> usize {
    let mut at = from;
    while chars.get(at).is_some_and(|ch| is_horizontal_space(*ch)) {
        at += 1;
    }
    at
}

#[cfg(test)]
mod tests {
    use dictation_types::{Term, TermId, TermKind, TermSource};

    use super::boundaries::cached_resources_ptr;
    use super::build_patterns;

    fn make_term(id: &str, canonical: &str, aliases: &[&str], source: TermSource) -> Term {
        Term::new(TermId::new(id), canonical, TermKind::Word, None)
            .unwrap()
            .with_source(source)
            .with_aliases(aliases.iter().copied())
    }

    #[test]
    fn word_segmenter_is_requested_only_for_enabled_unspaced_aliases() {
        let spaced_manual = make_term("1", "VoiceDeck", &["say so"], TermSource::Manual);
        let spaced_learned = make_term("2", "Kubernetes", &["kubernetis"], TermSource::Learned);
        let canonical_only_unspaced = make_term("3", "已学", &[], TermSource::Learned);
        let mut disabled_unspaced = make_term("4", "已学", &["以学"], TermSource::Learned);
        disabled_unspaced.enabled = false;

        assert!(!build_patterns(&[]).1);
        assert!(
            !build_patterns(&[
                spaced_manual,
                spaced_learned,
                canonical_only_unspaced,
                disabled_unspaced,
            ])
            .1
        );

        let manual_unspaced = make_term("5", "张伟", &["章伟"], TermSource::Manual);
        assert!(build_patterns(&[manual_unspaced]).1);

        let learned_unspaced = make_term("6", "已学", &["以学"], TermSource::Learned);
        assert!(build_patterns(&[learned_unspaced]).1);

        let mixed_alias = make_term("7", "已学App", &["以学app"], TermSource::Manual);
        assert!(build_patterns(&[mixed_alias]).1);

        assert_eq!(cached_resources_ptr(), cached_resources_ptr());
    }
}
