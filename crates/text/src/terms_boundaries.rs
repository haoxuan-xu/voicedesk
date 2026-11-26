use std::iter::once;
use std::sync::OnceLock;

use icu_collections::char16trie::Char16Trie;
use icu_properties::props::Script;
use icu_properties::{CodePointMapData, CodePointMapDataBorrowed};
use icu_provider::prelude::*;
use icu_segmenter::options::WordBreakInvariantOptions;
use icu_segmenter::provider::{Baked, DictionaryBreakData, SegmenterDictionaryAutoV2};
use icu_segmenter::{WordSegmenter, WordSegmenterBorrowed};

use super::is_unspaced;

struct SegmenterResources {
    segmenter: WordSegmenterBorrowed<'static>,
    cj_trie: Option<&'static Char16Trie<'static>>,
}

fn resources() -> &'static SegmenterResources {
    static RESOURCES: OnceLock<SegmenterResources> = OnceLock::new();
    RESOURCES.get_or_init(|| {
        let segmenter = WordSegmenter::new_auto(WordBreakInvariantOptions::default());
        let request = DataRequest {
            id: DataIdentifierBorrowed::for_marker_attributes(
                DataMarkerAttributes::from_str_or_panic("cjdict"),
            ),
            ..Default::default()
        };
        let cj_trie = DataProvider::<SegmenterDictionaryAutoV2>::load(&Baked, request)
            .ok()
            .and_then(|response| response.payload.get_static())
            .and_then(|data| match data {
                DictionaryBreakData::Char16Trie(trie) => Some(trie),
                _ => None,
            });
        SegmenterResources { segmenter, cj_trie }
    })
}

/// Word boundaries of a text indexed by character offset (`0..=char_len`).
pub(super) struct Segmentation {
    is_bound: Vec<bool>,
}

impl Segmentation {
    pub(super) fn new(text: &str, chars: &[char]) -> Self {
        let resources = resources();
        let char_len = chars.len();
        let mut is_bound = vec![false; char_len + 1];
        is_bound[0] = true;
        is_bound[char_len] = true;

        let scripts = CodePointMapData::<Script>::new();
        let all_dict_chars = resources.cj_trie.is_some()
            && !chars.is_empty()
            && chars.iter().all(|&ch| is_cj_dict_char(&scripts, ch));

        if !all_dict_chars {
            let mut char_offsets = text
                .char_indices()
                .enumerate()
                .map(|(char_idx, (byte_idx, _))| (byte_idx, char_idx))
                .chain(once((text.len(), char_len)))
                .peekable();
            for byte_offset in resources.segmenter.segment_str(text) {
                while let Some(&(byte_idx, _)) = char_offsets.peek()
                    && byte_idx < byte_offset
                {
                    char_offsets.next();
                }
                if let Some(&(byte_idx, char_idx)) = char_offsets.peek()
                    && byte_idx == byte_offset
                {
                    is_bound[char_idx] = true;
                }
            }
        }

        if let Some(trie) = resources.cj_trie {
            segment_dictionary_runs(chars, &scripts, trie, &mut is_bound);
        }

        Self { is_bound }
    }

    /// True when every unspaced edge of `orig[start..end]` falls on a word boundary.
    pub(super) fn aligns_alias(&self, orig: &[char], start: usize, end: usize) -> bool {
        let left_ok = !is_unspaced(orig[start]) || self.is_bound[start];
        let right_ok = !is_unspaced(orig[end - 1]) || self.is_bound[end];
        left_ok && right_ok
    }
}

fn is_cj_dict_char(scripts: &CodePointMapDataBorrowed<'_, Script>, ch: char) -> bool {
    matches!(scripts.get(ch), Script::Han | Script::Hiragana)
}

/// Segments contiguous Han/Hiragana runs by minimum cumulative dictionary cost using the weights
/// stored in the `cjdict` trie.
fn segment_dictionary_runs(
    chars: &[char],
    scripts: &CodePointMapDataBorrowed<'_, Script>,
    trie: &Char16Trie<'_>,
    is_bound: &mut [bool],
) {
    let unknown_cost = u32::from(u8::MAX);

    let mut i = 0;
    while i < chars.len() {
        if !is_cj_dict_char(scripts, chars[i]) {
            i += 1;
            continue;
        }
        let span_start = i;
        while i < chars.len() && is_cj_dict_char(scripts, chars[i]) {
            i += 1;
        }
        let span_end = i;
        let len = span_end - span_start;

        for bound in &mut is_bound[(span_start + 1)..span_end] {
            *bound = false;
        }
        is_bound[span_start] = true;
        is_bound[span_end] = true;

        let mut best = vec![u32::MAX; len + 1];
        let mut prev = vec![0usize; len + 1];
        best[0] = 0;

        for start in 0..len {
            if best[start] == u32::MAX {
                continue;
            }
            let mut cursor = trie.cursor();
            let mut had_single = false;
            for step in 0..(len - start) {
                cursor.step32(chars[span_start + start + step] as u32);
                if let Some(value) = cursor.value() {
                    let cost = u32::try_from(value).unwrap_or(unknown_cost);
                    let next_pos = start + step + 1;
                    if step == 0 {
                        had_single = true;
                    }
                    let total = best[start].saturating_add(cost);
                    if total < best[next_pos] {
                        best[next_pos] = total;
                        prev[next_pos] = start;
                    }
                }
                if cursor.is_empty() {
                    break;
                }
            }
            if !had_single {
                let total = best[start].saturating_add(unknown_cost);
                if total < best[start + 1] {
                    best[start + 1] = total;
                    prev[start + 1] = start;
                }
            }
        }

        let mut at = len;
        while at > 0 {
            let start = prev[at];
            is_bound[span_start + start] = true;
            at = start;
        }
    }
}

#[cfg(test)]
pub(super) fn cached_resources_ptr() -> *const () {
    std::ptr::from_ref(resources()).cast()
}

#[cfg(test)]
mod tests {
    use super::resources;

    fn lookup_cost(word: &str) -> Option<i32> {
        let trie = resources().cj_trie?;
        let mut cursor = trie.cursor();
        let mut value = None;
        for ch in word.chars() {
            cursor.step32(ch as u32);
            value = cursor.value();
            if cursor.is_empty() && value.is_none() {
                return None;
            }
        }
        value
    }

    #[test]
    fn cjdict_cost_table_loads_with_frequency_weights() {
        assert!(
            resources().cj_trie.is_some(),
            "cjdict trie must load from compiled segmenter data"
        );
        let common = lookup_cost("可以").expect("common word cost missing from cjdict");
        let rare = lookup_cost("和章").expect("rare bigram cost missing from cjdict");
        assert!(
            common > 0 && common < rare,
            "expected positive frequency cost ordering in cjdict, got common={common}, rare={rare}"
        );
    }
}
