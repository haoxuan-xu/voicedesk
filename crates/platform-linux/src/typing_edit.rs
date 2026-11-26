//! Keystrokes needed to rewrite tentative text already typed before the cursor into a newer
//! version, keeping the longest shared prefix untouched.

use unicode_segmentation::UnicodeSegmentation;

/// Keystrokes that turn the pending text already on screen into the next version, leaving their
/// longest shared prefix untouched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TypingEdit<'a> {
    /// Backspace count in Unicode extended grapheme clusters: one backspace removes one
    /// user-perceived character in the target application (including combining marks, skin-tone
    /// modifiers, flag pairs, and zero-width joiner emoji sequences).
    pub backspaces: usize,
    /// Suffix of the next text to type after pressing backspace.
    pub insert: &'a str,
}

impl TypingEdit<'_> {
    pub fn is_empty(&self) -> bool {
        self.backspaces == 0 && self.insert.is_empty()
    }
}

/// Computes the fewest backspaces and the trailing slice of `next` that rewrite `shown` into
/// `next`.
///
/// Both prefix matching and `backspaces` operate on Unicode extended grapheme clusters so a
/// single backspace matches what target applications delete as one user-perceived character, and
/// `backspaces` never exceeds the number of clusters in `shown`.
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
