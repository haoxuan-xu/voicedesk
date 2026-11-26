use std::collections::HashSet;
use std::ops::Range;

use icu_properties::CodePointMapData;
use icu_properties::props::GeneralCategory;
use unicode_segmentation::UnicodeSegmentation;

use crate::case::fold_case;
use crate::pause_data::{is_comma, is_line_break, is_sentence_end};
use crate::punctuation_data::{is_clause_ending, is_closer, is_opener, is_quote};

#[path = "diff_unspaced.rs"]
mod unspaced;

use unspaced::{TrimmedHunk, expand_if_short, merge_bridged_hunks};

/// A single `misheard -> canonical` pair extracted from a before/after text diff.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct LearningPair {
    pub misheard: String,
    pub canonical: String,
}

/// Thresholds controlling how [`extract_learning_pairs`] filters rewrites and candidate sizes.
#[derive(Debug, Clone, PartialEq)]
pub struct LearningDiffConfig {
    pub min_candidate_graphemes: usize,
    pub max_candidate_graphemes: usize,
    pub max_edits_per_utterance: usize,
    pub min_similarity: f64,
}

/// Extracts candidate `misheard -> canonical` vocabulary pairs from `before` and `after`.
///
/// Uses UAX #29 standard word boundaries for alignment and extended grapheme clusters for length
/// and utterance similarity checks, treating every script uniformly without whitespace splitting
/// or language-specific word lists. Returns an empty list when the change looks like a rewrite
/// (too many edits or similarity below `config.min_similarity`).
pub fn extract_learning_pairs(
    before: &str,
    after: &str,
    config: &LearningDiffConfig,
) -> Vec<LearningPair> {
    let before = before.trim();
    let after = after.trim();
    if before.is_empty() || after.is_empty() || before == after {
        return Vec::new();
    }
    if config.max_edits_per_utterance == 0
        || config.min_candidate_graphemes == 0
        || config.max_candidate_graphemes < config.min_candidate_graphemes
    {
        return Vec::new();
    }
    if grapheme_similarity(before, after) < config.min_similarity {
        return Vec::new();
    }

    let before_tokens: Vec<&str> = before.split_word_bounds().collect();
    let after_tokens: Vec<&str> = after.split_word_bounds().collect();
    let raw_hunks = diff_hunks(&before_tokens, &after_tokens);

    let mut trimmed_hunks = Vec::new();
    for hunk in raw_hunks {
        let before_trimmed = trim_delimiter_tokens(&before_tokens, hunk.before);
        let after_trimmed = trim_delimiter_tokens(&after_tokens, hunk.after);
        if before_trimmed.is_empty() && after_trimmed.is_empty() {
            continue;
        }
        let misheard: String = before_tokens[before_trimmed.clone()].concat();
        let canonical: String = after_tokens[after_trimmed.clone()].concat();
        if misheard == canonical {
            continue;
        }
        if !misheard.is_empty()
            && !canonical.is_empty()
            && is_sentence_initial_capitalization(
                &before_tokens,
                before_trimmed.start,
                &misheard,
                &canonical,
            )
        {
            continue;
        }
        trimmed_hunks.push(TrimmedHunk {
            before: before_trimmed,
            after: after_trimmed,
            merged: false,
        });
    }

    let mut hunks = merge_bridged_hunks(
        trimmed_hunks,
        &before_tokens,
        &after_tokens,
        config.min_candidate_graphemes,
    );
    if hunks.len() > config.max_edits_per_utterance {
        return Vec::new();
    }

    let mut pairs = Vec::new();
    let mut seen: HashSet<(String, String)> = HashSet::new();

    for i in 0..hunks.len() {
        let before_range = hunks[i].before.clone();
        let after_range = hunks[i].after.clone();
        if before_range.is_empty() || after_range.is_empty() {
            continue;
        }
        let misheard: String = before_tokens[before_range.clone()].concat();
        let canonical: String = after_tokens[after_range.clone()].concat();
        if !has_alphanumeric(&misheard) || !has_alphanumeric(&canonical) {
            continue;
        }

        let min_b = if i > 0 { hunks[i - 1].before.end } else { 0 };
        let min_a = if i > 0 { hunks[i - 1].after.end } else { 0 };
        let max_b = if i + 1 < hunks.len() {
            hunks[i + 1].before.start
        } else {
            before_tokens.len()
        };
        let max_a = if i + 1 < hunks.len() {
            hunks[i + 1].after.start
        } else {
            after_tokens.len()
        };
        let (expanded_b, expanded_a) = expand_if_short(
            &before_tokens,
            &after_tokens,
            before_range,
            after_range,
            min_b..max_b,
            min_a..max_a,
            config.min_candidate_graphemes,
        );
        hunks[i].before = expanded_b.clone();
        hunks[i].after = expanded_a.clone();
        let misheard: String = before_tokens[expanded_b].concat();
        let canonical: String = after_tokens[expanded_a].concat();

        let misheard_len = misheard.graphemes(true).count();
        let canonical_len = canonical.graphemes(true).count();
        if misheard_len < config.min_candidate_graphemes
            || misheard_len > config.max_candidate_graphemes
            || canonical_len < config.min_candidate_graphemes
            || canonical_len > config.max_candidate_graphemes
        {
            continue;
        }
        if seen.insert((fold_case(&misheard), canonical.clone())) {
            pairs.push(LearningPair {
                misheard,
                canonical,
            });
        }
    }

    pairs
}

/// Normalised case-folded extended grapheme cluster similarity in `[0.0, 1.0]`.
pub fn grapheme_similarity(before: &str, after: &str) -> f64 {
    let folded_before = fold_case(before.trim());
    let folded_after = fold_case(after.trim());
    let a: Vec<&str> = folded_before.graphemes(true).collect();
    let b: Vec<&str> = folded_after.graphemes(true).collect();
    let max_len = a.len().max(b.len());
    if max_len == 0 {
        return 1.0;
    }
    let dist = grapheme_edit_distance(&a, &b);
    (1.0 - dist as f64 / max_len as f64).clamp(0.0, 1.0)
}

fn grapheme_edit_distance(a: &[&str], b: &[&str]) -> usize {
    let prefix = a.iter().zip(b.iter()).take_while(|(x, y)| x == y).count();
    let a = &a[prefix..];
    let b = &b[prefix..];
    let suffix = a
        .iter()
        .rev()
        .zip(b.iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let a = &a[..a.len() - suffix];
    let b = &b[..b.len() - suffix];

    if a.is_empty() {
        return b.len();
    }
    if b.is_empty() {
        return a.len();
    }

    let (rows, cols) = if a.len() >= b.len() { (a, b) } else { (b, a) };
    let mut prev: Vec<usize> = (0..=cols.len()).collect();
    let mut curr = vec![0; cols.len() + 1];

    for (i, &rg) in rows.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &cg) in cols.iter().enumerate() {
            let cost = usize::from(rg != cg);
            let delete = prev[j + 1] + 1;
            let insert = curr[j] + 1;
            let substitute = prev[j] + cost;
            curr[j + 1] = delete.min(insert).min(substitute);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[cols.len()]
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RawHunk {
    before: Range<usize>,
    after: Range<usize>,
}

/// Computes minimal contiguous differing spans between `before` and `after` using Myers diff
/// over non-whitespace tokens, then maps each differing span back to original token ranges so
/// spaces inside multi-word phrases are preserved and spaces never act as false diff anchors.
fn diff_hunks(before: &[&str], after: &[&str]) -> Vec<RawHunk> {
    let b_nw: Vec<(usize, &str)> = before
        .iter()
        .enumerate()
        .filter(|(_, token)| !token.chars().all(char::is_whitespace))
        .map(|(idx, &token)| (idx, token))
        .collect();
    let a_nw: Vec<(usize, &str)> = after
        .iter()
        .enumerate()
        .filter(|(_, token)| !token.chars().all(char::is_whitespace))
        .map(|(idx, &token)| (idx, token))
        .collect();

    let b_strs: Vec<&str> = b_nw.iter().map(|(_, token)| *token).collect();
    let a_strs: Vec<&str> = a_nw.iter().map(|(_, token)| *token).collect();

    let prefix = b_strs
        .iter()
        .zip(a_strs.iter())
        .take_while(|(a, b)| a == b)
        .count();
    let b_rem = &b_strs[prefix..];
    let a_rem = &a_strs[prefix..];
    let suffix = b_rem
        .iter()
        .rev()
        .zip(a_rem.iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let b_mid = &b_rem[..b_rem.len() - suffix];
    let a_mid = &a_rem[..a_rem.len() - suffix];

    let to_orig_range = |nw: &[(usize, &str)], range: Range<usize>| -> Range<usize> {
        if range.is_empty() {
            let pos = nw.get(range.start).map_or(0, |(idx, _)| *idx);
            pos..pos
        } else {
            let start = nw[range.start].0;
            let end = nw[range.end - 1].0 + 1;
            start..end
        }
    };

    if b_mid.is_empty() && a_mid.is_empty() {
        return Vec::new();
    }
    if b_mid.is_empty() || a_mid.is_empty() {
        return vec![RawHunk {
            before: to_orig_range(&b_nw, prefix..prefix + b_mid.len()),
            after: to_orig_range(&a_nw, prefix..prefix + a_mid.len()),
        }];
    }

    let ops = myers_ops(b_mid, a_mid);
    let mut hunks = Vec::new();
    let mut b_pos = prefix;
    let mut a_pos = prefix;
    let mut current: Option<RawHunk> = None;

    for op in ops {
        match op {
            DiffOp::Equal => {
                if let Some(hunk) = current.take() {
                    hunks.push(RawHunk {
                        before: to_orig_range(&b_nw, hunk.before),
                        after: to_orig_range(&a_nw, hunk.after),
                    });
                }
                b_pos += 1;
                a_pos += 1;
            }
            DiffOp::Delete => {
                match current.as_mut() {
                    Some(hunk) => hunk.before.end = b_pos + 1,
                    None => {
                        current = Some(RawHunk {
                            before: b_pos..b_pos + 1,
                            after: a_pos..a_pos,
                        });
                    }
                }
                b_pos += 1;
            }
            DiffOp::Insert => {
                match current.as_mut() {
                    Some(hunk) => hunk.after.end = a_pos + 1,
                    None => {
                        current = Some(RawHunk {
                            before: b_pos..b_pos,
                            after: a_pos..a_pos + 1,
                        });
                    }
                }
                a_pos += 1;
            }
        }
    }
    if let Some(hunk) = current {
        hunks.push(RawHunk {
            before: to_orig_range(&b_nw, hunk.before),
            after: to_orig_range(&a_nw, hunk.after),
        });
    }
    hunks
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiffOp {
    Equal,
    Delete,
    Insert,
}

fn myers_ops(a: &[&str], b: &[&str]) -> Vec<DiffOp> {
    let n = a.len();
    let m = b.len();
    let max_d = n + m;
    let offset = max_d;
    let mut v = vec![0usize; 2 * max_d + 1];
    let mut trace: Vec<Vec<usize>> = Vec::new();

    'search: for d in 0..=max_d {
        let lo = offset - d;
        let hi = offset + d;
        trace.push(v[lo..=hi].to_vec());

        let mut k_idx = 0usize;
        while k_idx <= 2 * d {
            let k = k_idx as isize - d as isize;
            let idx = (offset as isize + k) as usize;
            let go_down = k == -(d as isize) || (k != d as isize && v[idx - 1] < v[idx + 1]);
            let mut x = if go_down { v[idx + 1] } else { v[idx - 1] + 1 };
            let mut y = (x as isize - k) as usize;
            while x < n && y < m && a[x] == b[y] {
                x += 1;
                y += 1;
            }
            v[idx] = x;
            if x >= n && y >= m {
                break 'search;
            }
            k_idx += 2;
        }
    }

    let mut ops = Vec::with_capacity(max_d);
    let mut x = n;
    let mut y = m;

    for d in (1..trace.len()).rev() {
        let prev = &trace[d];
        let k = x as isize - y as isize;
        let d_isize = d as isize;
        let prev_idx = |diag: isize| -> usize { (diag + d_isize) as usize };
        let go_down =
            k == -d_isize || (k != d_isize && prev[prev_idx(k - 1)] < prev[prev_idx(k + 1)]);
        let prev_k = if go_down { k + 1 } else { k - 1 };
        let prev_x = prev[prev_idx(prev_k)];
        let prev_y = (prev_x as isize - prev_k) as usize;

        while x > prev_x && y > prev_y {
            ops.push(DiffOp::Equal);
            x -= 1;
            y -= 1;
        }
        if go_down {
            ops.push(DiffOp::Insert);
            y -= 1;
        } else {
            ops.push(DiffOp::Delete);
            x -= 1;
        }
    }

    while x > 0 && y > 0 {
        ops.push(DiffOp::Equal);
        x -= 1;
        y -= 1;
    }
    ops.reverse();
    ops
}

fn trim_delimiter_tokens(tokens: &[&str], range: Range<usize>) -> Range<usize> {
    let mut start = range.start;
    let mut end = range.end;
    while start < end && is_delimiter_token(tokens[start]) {
        start += 1;
    }
    while end > start && is_delimiter_token(tokens[end - 1]) {
        end -= 1;
    }
    start..end
}

fn is_delimiter_token(token: &str) -> bool {
    !token.is_empty() && token.chars().all(is_edge_delimiter_char)
}

fn is_edge_delimiter_char(ch: char) -> bool {
    if ch.is_whitespace()
        || is_clause_ending(ch)
        || is_comma(ch)
        || is_sentence_end(ch)
        || is_opener(ch)
        || is_closer(ch)
        || is_quote(ch)
        || matches!(ch, '\u{FF1A}' | '\u{FF1B}')
    {
        return true;
    }
    matches!(
        CodePointMapData::<GeneralCategory>::new().get(ch),
        GeneralCategory::OpenPunctuation
            | GeneralCategory::ClosePunctuation
            | GeneralCategory::InitialPunctuation
            | GeneralCategory::FinalPunctuation
    )
}

fn has_alphanumeric(text: &str) -> bool {
    text.chars().any(char::is_alphanumeric)
}

/// True when `misheard` and `canonical` differ solely by capitalising the very first grapheme at
/// the start of a sentence (e.g. `"hello"` -> `"Hello"` after a full stop or at text start).
/// Mid-sentence capitalisation and non-initial casing changes (`"iphone"` -> `"iPhone"`,
/// `"api"` -> `"API"`) return `false` so proper nouns and acronyms are still learned.
fn is_sentence_initial_capitalization(
    before_tokens: &[&str],
    before_start: usize,
    misheard: &str,
    canonical: &str,
) -> bool {
    if fold_case(misheard) != fold_case(canonical) {
        return false;
    }
    let m_graphemes: Vec<&str> = misheard.graphemes(true).collect();
    let c_graphemes: Vec<&str> = canonical.graphemes(true).collect();
    if m_graphemes.is_empty() || m_graphemes.len() != c_graphemes.len() {
        return false;
    }
    if m_graphemes[1..] != c_graphemes[1..] {
        return false;
    }
    let first_upgraded = m_graphemes[0].chars().any(char::is_lowercase)
        && c_graphemes[0].chars().any(char::is_uppercase);
    if !first_upgraded {
        return false;
    }
    is_at_sentence_start(before_tokens, before_start)
}

fn is_at_sentence_start(tokens: &[&str], at: usize) -> bool {
    for &token in tokens[..at].iter().rev() {
        for ch in token.chars().rev() {
            if is_line_break(ch) {
                return true;
            }
            if ch.is_whitespace() || is_opener(ch) || is_quote(ch) {
                continue;
            }
            return is_sentence_end(ch);
        }
    }
    true
}
