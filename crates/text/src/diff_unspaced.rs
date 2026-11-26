use std::ops::Range;

use icu_properties::CodePointMapData;
use icu_properties::props::Script;
use unicode_segmentation::UnicodeSegmentation;

use super::{has_alphanumeric, is_delimiter_token};
use crate::script_data::{Spacing, spacing};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct TrimmedHunk {
    pub(super) before: Range<usize>,
    pub(super) after: Range<usize>,
    pub(super) merged: bool,
}

/// Merges two adjacent short unspaced substitutions separated by a single unchanged token of the
/// same script (e.g. a three-character name whose first and third characters were both misheard)
/// so the whole term is learned instead of split fragments. Does not chain across further gaps.
pub(super) fn merge_bridged_hunks(
    hunks: Vec<TrimmedHunk>,
    before_tokens: &[&str],
    after_tokens: &[&str],
    min_graphemes: usize,
) -> Vec<TrimmedHunk> {
    let mut out: Vec<TrimmedHunk> = Vec::with_capacity(hunks.len());
    for hunk in hunks {
        if let Some(prev) = out.last_mut()
            && !prev.merged
            && can_merge_bridged(prev, &hunk, before_tokens, after_tokens, min_graphemes)
        {
            prev.before.end = hunk.before.end;
            prev.after.end = hunk.after.end;
            prev.merged = true;
            continue;
        }
        out.push(hunk);
    }
    out
}

/// Expands a short unspaced substitution into adjacent unchanged unspaced tokens until both sides
/// reach `min_graphemes` or hit a boundary (text edge, delimiter, spaced token, or neighbouring
/// hunk). Prefers adjacent tokens in the short side's script over script transitions, breaking
/// ties by alternating right then left.
pub(super) fn expand_if_short(
    before_tokens: &[&str],
    after_tokens: &[&str],
    before_range: Range<usize>,
    after_range: Range<usize>,
    before_bounds: Range<usize>,
    after_bounds: Range<usize>,
    min_graphemes: usize,
) -> (Range<usize>, Range<usize>) {
    let misheard: String = before_tokens[before_range.clone()].concat();
    let canonical: String = after_tokens[after_range.clone()].concat();
    let misheard_short = misheard.graphemes(true).count() < min_graphemes;
    let canonical_short = canonical.graphemes(true).count() < min_graphemes;
    if !(misheard_short && is_unspaced_token(&misheard))
        && !(canonical_short && is_unspaced_token(&canonical))
    {
        return (before_range, after_range);
    }

    let preferred_script = (canonical_short && is_unspaced_token(&canonical))
        .then(|| token_script(&canonical))
        .flatten()
        .or_else(|| {
            (misheard_short && is_unspaced_token(&misheard))
                .then(|| token_script(&misheard))
                .flatten()
        });

    let mut before_range = before_range;
    let mut after_range = after_range;
    let mut prefer_right = true;
    loop {
        let b_len = before_tokens[before_range.clone()]
            .concat()
            .graphemes(true)
            .count();
        let a_len = after_tokens[after_range.clone()]
            .concat()
            .graphemes(true)
            .count();
        if b_len >= min_graphemes && a_len >= min_graphemes {
            break;
        }
        let can_left = before_range.start > before_bounds.start
            && after_range.start > after_bounds.start
            && is_expandable_neighbor(
                before_tokens,
                after_tokens,
                before_range.start - 1,
                after_range.start - 1,
            );
        let can_right = before_range.end < before_bounds.end
            && after_range.end < after_bounds.end
            && is_expandable_neighbor(
                before_tokens,
                after_tokens,
                before_range.end,
                after_range.end,
            );

        let take_right = match (can_left, can_right) {
            (false, false) => break,
            (false, true) => true,
            (true, false) => false,
            (true, true) => {
                let left_same = preferred_script.is_some()
                    && token_script(before_tokens[before_range.start - 1]) == preferred_script;
                let right_same = preferred_script.is_some()
                    && token_script(before_tokens[before_range.end]) == preferred_script;
                match (left_same, right_same) {
                    (false, true) => true,
                    (true, false) => false,
                    _ => prefer_right,
                }
            }
        };
        if take_right {
            before_range.end += 1;
            after_range.end += 1;
        } else {
            before_range.start -= 1;
            after_range.start -= 1;
        }
        prefer_right = !take_right;
    }
    (before_range, after_range)
}

fn can_merge_bridged(
    prev: &TrimmedHunk,
    curr: &TrimmedHunk,
    before_tokens: &[&str],
    after_tokens: &[&str],
    min_graphemes: usize,
) -> bool {
    if prev.before.is_empty()
        || prev.after.is_empty()
        || curr.before.is_empty()
        || curr.after.is_empty()
    {
        return false;
    }
    if curr.before.start != prev.before.end + 1 || curr.after.start != prev.after.end + 1 {
        return false;
    }
    if !is_expandable_neighbor(before_tokens, after_tokens, prev.before.end, prev.after.end) {
        return false;
    }
    let Some(bridge_script) = token_script(before_tokens[prev.before.end]) else {
        return false;
    };
    is_short_hunk_in_script(
        prev,
        before_tokens,
        after_tokens,
        min_graphemes,
        bridge_script,
    ) && is_short_hunk_in_script(
        curr,
        before_tokens,
        after_tokens,
        min_graphemes,
        bridge_script,
    )
}

fn is_short_hunk_in_script(
    hunk: &TrimmedHunk,
    before_tokens: &[&str],
    after_tokens: &[&str],
    min_graphemes: usize,
    expected_script: Script,
) -> bool {
    let b_text: String = before_tokens[hunk.before.clone()].concat();
    let a_text: String = after_tokens[hunk.after.clone()].concat();
    let short = b_text.graphemes(true).count() < min_graphemes
        || a_text.graphemes(true).count() < min_graphemes;
    short
        && is_unspaced_token(&b_text)
        && is_unspaced_token(&a_text)
        && token_script(&b_text) == Some(expected_script)
        && token_script(&a_text) == Some(expected_script)
}

fn is_expandable_neighbor(
    before_tokens: &[&str],
    after_tokens: &[&str],
    b_idx: usize,
    a_idx: usize,
) -> bool {
    let token = before_tokens[b_idx];
    token == after_tokens[a_idx] && !is_delimiter_token(token) && is_unspaced_token(token)
}

fn is_unspaced_char(ch: char) -> bool {
    matches!(spacing(ch), Spacing::None | Spacing::BetweenPhrases)
}

fn is_unspaced_token(token: &str) -> bool {
    has_alphanumeric(token) && token.chars().any(is_unspaced_char)
}

fn token_script(token: &str) -> Option<Script> {
    let scripts = CodePointMapData::<Script>::new();
    token
        .chars()
        .filter(|ch| ch.is_alphanumeric())
        .map(|ch| scripts.get(ch))
        .find(|script| !matches!(*script, Script::Common | Script::Inherited))
}
