//! Grapheme-cluster diffing and UTF-16 batching for live in-place typing updates.

use unicode_segmentation::UnicodeSegmentation;

/// Keystrokes that rewrite the tentative text already on screen into the next version, keeping
/// their longest shared grapheme-cluster prefix untouched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TypingEdit<'a> {
    /// Backspace count in Unicode extended grapheme clusters so one backspace matches one
    /// user-perceived character and never deletes past the start of `shown`.
    pub backspaces: usize,
    /// Trailing slice of `next` to type after the backspaces.
    pub insert: &'a str,
}

impl TypingEdit<'_> {
    pub fn is_empty(&self) -> bool {
        self.backspaces == 0 && self.insert.is_empty()
    }
}

/// Computes the fewest extended-grapheme-cluster backspaces and the trailing slice of `next`
/// needed to turn `shown` into `next`.
pub fn typing_edit<'a>(shown: &str, next: &'a str) -> TypingEdit<'a> {
    let mut shown_clusters = shown.graphemes(true);
    let mut next_clusters = next.grapheme_indices(true).peekable();
    let diverge_byte;
    let backspaces;

    loop {
        match (shown_clusters.next(), next_clusters.peek()) {
            (Some(old), Some(&(_, new))) if old == new => {
                next_clusters.next();
            }
            (Some(_), Some(&(idx, _))) => {
                diverge_byte = idx;
                backspaces = 1 + shown_clusters.count();
                break;
            }
            (Some(_), None) => {
                diverge_byte = next.len();
                backspaces = 1 + shown_clusters.count();
                break;
            }
            (None, Some(&(idx, _))) => {
                diverge_byte = idx;
                backspaces = 0;
                break;
            }
            (None, None) => {
                diverge_byte = next.len();
                backspaces = 0;
                break;
            }
        }
    }

    TypingEdit {
        backspaces,
        insert: &next[diverge_byte..],
    }
}

/// Splits `text` into UTF-16 code-unit batches of at most `max_units` (clamped to at least 2 so
/// surrogate pairs are never split). Extended grapheme clusters are kept whole whenever a single
/// cluster fits within `max_units`.
pub fn grapheme_utf16_chunks(text: &str, max_units: usize) -> Vec<Vec<u16>> {
    let limit = max_units.max(2);
    let mut chunks = Vec::new();
    let mut chunk: Vec<u16> = Vec::new();
    let mut scalar_buf = [0_u16; 2];

    for grapheme in text.graphemes(true) {
        let cluster_units: usize = grapheme.chars().map(char::len_utf16).sum();
        if cluster_units <= limit {
            if chunk.len() + cluster_units > limit {
                chunks.push(std::mem::take(&mut chunk));
            }
            chunk.extend(grapheme.encode_utf16());
        } else {
            for ch in grapheme.chars() {
                let units = ch.encode_utf16(&mut scalar_buf);
                if chunk.len() + units.len() > limit {
                    chunks.push(std::mem::take(&mut chunk));
                }
                chunk.extend_from_slice(units);
            }
        }
    }
    if !chunk.is_empty() {
        chunks.push(chunk);
    }
    chunks
}
