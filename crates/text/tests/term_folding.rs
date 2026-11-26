use dictation_types::{Language, Term, TermId, TermKind};
use text::fold_case;

fn term(text: &str, tag: &str) -> Term {
    Term::new(
        TermId::new("t"),
        text,
        TermKind::Word,
        Language::parse(tag).unwrap(),
    )
    .unwrap()
}

#[test]
fn dotted_and_dotless_i_fold_with_plain_i() {
    assert_eq!(fold_case("İstanbul"), fold_case("istanbul"));
    assert_eq!(fold_case("ISTANBUL"), fold_case("ıstanbul"));
    assert_eq!(
        text::restore_spelling(&term("İstanbul", "tr"), "ISTANBUL"),
        Some("İstanbul")
    );
}

#[test]
fn a_combining_dot_is_not_thrown_away() {
    assert_ne!(fold_case("e\u{307}"), fold_case("e"));
}

#[test]
fn surrounding_whitespace_does_not_prevent_a_match() {
    let t = term("Zentrava", "en");
    assert_eq!(text::restore_spelling(&t, " zentrava"), Some("Zentrava"));
    assert_eq!(text::restore_spelling(&t, "ZENTRAVA\n"), Some("Zentrava"));
    assert_eq!(
        text::restore_spelling(&t, "zentrava."),
        None,
        "punctuation is the caller's to strip"
    );
}

#[test]
fn letter_case_is_ignored_in_scripts_that_have_it() {
    assert_eq!(
        text::restore_spelling(&term("Тбилиси", "ru"), "ТБИЛИСИ"),
        Some("Тбилиси")
    );
    assert_eq!(
        text::restore_spelling(&term("Αθήνα", "el"), "ΑΘΉΝΑ"),
        Some("Αθήνα")
    );
    assert_eq!(
        text::restore_spelling(&term("Straße", "de"), "STRASSE"),
        Some("Straße")
    );
}

#[test]
fn the_capital_sharp_s_folds_with_the_small_one_and_with_double_s() {
    assert_eq!(fold_case("STRAẞE"), fold_case("Straße"));
    assert_eq!(fold_case("STRAẞE"), fold_case("STRASSE"));
    for written in ["STRAẞE", "straße", "STRASSE", "strasse"] {
        assert_eq!(
            text::restore_spelling(&term("Straße", "de"), written),
            Some("Straße"),
            "{written}"
        );
    }
    assert_eq!(
        text::restore_spelling(&term("GROẞ", "de"), "groß"),
        Some("GROẞ")
    );
}
