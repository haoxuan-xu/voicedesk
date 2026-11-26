use std::iter::once;

use dictation_types::Term;

/// Not locale-specific (`İ` and `ı` both fold to `i`). Does not normalize composed and
/// decomposed forms; do that before calling.
pub fn fold_case(text: &str) -> String {
    text.chars()
        .map(|ch| if ch == '\u{0130}' { 'i' } else { ch })
        .collect::<String>()
        .to_lowercase()
        .to_uppercase()
        .to_lowercase()
}

/// The term's canonical spelling when `candidate` is it or one of its aliases, ignoring case
/// (see [`fold_case`]) and surrounding whitespace. `None` for a disabled term.
pub fn restore_spelling<'a>(term: &'a Term, candidate: &str) -> Option<&'a str> {
    if !term.enabled {
        return None;
    }
    let wanted = fold_case(candidate.trim());
    let is_match = once(&term.canonical)
        .chain(term.aliases.iter())
        .any(|known| fold_case(known.trim()) == wanted);
    is_match.then_some(term.canonical.as_str())
}
