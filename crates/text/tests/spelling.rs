mod support;

use dictation_types::{Term, TermId, TermKind};
use support::lang;
use text::restore_spelling;

fn term(canonical: &str, tag: &str) -> Term {
    Term::new(
        TermId::new("term-1"),
        canonical,
        TermKind::ProperNoun,
        lang(tag),
    )
    .unwrap()
}

#[test]
fn a_term_matches_itself_and_returns_the_canonical_spelling() {
    for (canonical, tag) in [
        ("Zentrava", "en"),
        ("São Paulo", "pt-BR"),
        ("Москва", "ru"),
        ("Θεσσαλονίκη", "el"),
        ("서울", "ko"),
        ("東京", "ja"),
        ("ঢাকা", "bn"),
        ("القاهرة", "ar"),
        ("กรุงเทพ", "th"),
    ] {
        assert_eq!(
            restore_spelling(&term(canonical, tag), canonical),
            Some(canonical)
        );
    }
}

#[test]
fn matching_ignores_letter_case_in_accented_latin() {
    let cases = [
        (
            "São Paulo",
            "pt-BR",
            vec!["são paulo", "SÃO PAULO", "sÃO pAULO"],
        ),
        ("Łódź", "pl", vec!["łódź", "ŁÓDŹ"]),
        ("Ångström", "sv", vec!["ångström", "ÅNGSTRÖM"]),
        ("Élysée", "fr", vec!["élysée", "ÉLYSÉE"]),
        ("Đà Nẵng", "vi", vec!["đà nẵng", "ĐÀ NẴNG"]),
        ("Zentrava", "en", vec!["zentrava", "ZENTRAVA", "zEnTrAvA"]),
    ];
    for (canonical, tag, candidates) in cases {
        let term = term(canonical, tag);
        for candidate in candidates {
            assert_eq!(
                restore_spelling(&term, candidate),
                Some(canonical),
                "{candidate}"
            );
        }
    }
}

#[test]
fn matching_ignores_letter_case_in_cyrillic_greek_and_armenian() {
    let cases = [
        ("Москва", "ru", vec!["москва", "МОСКВА", "мОСКВА"]),
        ("Київ", "uk", vec!["київ", "КИЇВ"]),
        ("Θεσσαλονίκη", "el", vec!["θεσσαλονίκη", "ΘΕΣΣΑΛΟΝΊΚΗ"]),
        ("Οδυσσέας", "el", vec!["οδυσσέας", "ΟΔΥΣΣΈΑΣ"]),
        ("Երևան", "hy", vec!["երևան"]),
    ];
    for (canonical, tag, candidates) in cases {
        let term = term(canonical, tag);
        for candidate in candidates {
            assert_eq!(
                restore_spelling(&term, candidate),
                Some(canonical),
                "{candidate}"
            );
        }
    }
}

#[test]
fn matching_ignores_letter_case_for_the_german_sharp_s() {
    let street = term("Straße", "de");
    assert_eq!(restore_spelling(&street, "straße"), Some("Straße"));
    assert_eq!(restore_spelling(&street, "STRASSE"), Some("Straße"));
}

#[test]
fn matching_ignores_letter_case_for_the_turkish_dotted_i() {
    let city = term("İstanbul", "tr");
    assert_eq!(restore_spelling(&city, "İSTANBUL"), Some("İstanbul"));
    assert_eq!(restore_spelling(&city, "istanbul"), Some("İstanbul"));
}

#[test]
fn an_alias_is_written_back_as_the_canonical_spelling() {
    let cases = [
        (
            "Zentrava",
            "en",
            vec!["zentraver", "zen trava"],
            "ZEN TRAVA",
        ),
        ("São Paulo", "pt-BR", vec!["sao paulo", "sampa"], "Sampa"),
        ("Москва", "ru", vec!["масква"], "МАСКВА"),
        ("東京", "ja", vec!["とうきょう", "トウキョウ"], "とうきょう"),
        ("서울", "ko", vec!["seoul"], "SEOUL"),
        ("ঢাকা", "bn", vec!["dhaka", "ঢাকা শহর"], "Dhaka"),
    ];
    for (canonical, tag, aliases, heard) in cases {
        let term = term(canonical, tag).with_aliases(aliases.clone());
        assert_eq!(restore_spelling(&term, heard), Some(canonical), "{heard}");
        for alias in aliases {
            assert_eq!(restore_spelling(&term, alias), Some(canonical), "{alias}");
        }
    }
}

#[test]
fn something_that_is_neither_the_term_nor_an_alias_does_not_match() {
    let term = term("São Paulo", "pt-BR").with_aliases(["sampa"]);
    for candidate in [
        "São",
        "Paulo",
        "São Paulo city",
        "Rio de Janeiro",
        "",
        "Москва",
    ] {
        assert_eq!(restore_spelling(&term, candidate), None, "{candidate:?}");
    }
}

#[test]
fn a_disabled_term_matches_nothing() {
    let mut disabled = term("Москва", "ru").with_aliases(["масква"]);
    disabled.enabled = false;
    for candidate in ["Москва", "москва", "МОСКВА", "масква"] {
        assert_eq!(restore_spelling(&disabled, candidate), None, "{candidate}");
    }
    disabled.enabled = true;
    assert_eq!(restore_spelling(&disabled, "москва"), Some("Москва"));
}
