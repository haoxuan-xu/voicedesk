mod support;

use std::collections::HashSet;

use dictation_types::{
    ErrorKind, FillerWord, ReplacementKind, ReplacementRule, RuleId, Term, TermId, TermKind,
    TermSource,
};
use support::lang;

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
fn a_blank_term_is_rejected() {
    for blank in ["", " ", "\t\n", "\u{3000}"] {
        let result = Term::new(TermId::new("t"), blank, TermKind::Word, lang("ko"));
        assert_eq!(result.unwrap_err().kind, ErrorKind::Validation, "{blank:?}");
    }
}

#[test]
fn a_term_can_be_in_any_language() {
    for tag in [
        "pt-BR",
        "it",
        "bn-IN",
        "ru",
        "ko",
        "fr",
        "sw",
        "yue",
        "zh-Hant-HK",
        "haw",
    ] {
        let made = Term::new(TermId::new("t"), "x", TermKind::Word, lang(tag)).unwrap();
        assert_eq!(made.language, Some(lang(tag)));
        assert_eq!(made.source, TermSource::Manual);
        assert!(made.enabled);
        assert!(made.aliases.is_empty());
        assert_eq!(made.phonemes, None);
    }
}

#[test]
fn a_term_can_apply_across_all_languages_and_record_its_source() {
    let manual = Term::new(TermId::new("t1"), "VoiceDeck", TermKind::ProperNoun, None).unwrap();
    assert_eq!(manual.language, None);
    assert_eq!(manual.source, TermSource::Manual);

    let learned = Term::new(TermId::new("t2"), "PostgreSQL", TermKind::Word, None)
        .unwrap()
        .with_source(TermSource::Learned)
        .with_aliases(["postgres", "  ", "波斯特"]);
    assert_eq!(learned.source, TermSource::Learned);
    assert_eq!(learned.aliases, ["postgres", "波斯特"]);

    for source in TermSource::ALL {
        assert_eq!(source.as_str().parse::<TermSource>().unwrap(), source);
    }
    for kind in TermKind::ALL {
        assert_eq!(kind.as_str().parse::<TermKind>().unwrap(), kind);
    }
    for kind in ReplacementKind::ALL {
        assert_eq!(kind.as_str().parse::<ReplacementKind>().unwrap(), kind);
    }
}

#[test]
fn a_term_weight_is_never_negative() {
    assert_eq!(term("x", "it").with_weight(-3.0).weight, Some(0.0));
    assert_eq!(term("x", "it").with_weight(2.5).weight, Some(2.5));
}

#[test]
fn a_term_keeps_the_pronunciation_it_was_given() {
    assert_eq!(
        term("Nguyễn", "vi")
            .with_phonemes("ŋwiən")
            .phonemes
            .as_deref(),
        Some("ŋwiən")
    );
}

#[test]
fn an_empty_replacement_pattern_is_rejected() {
    for kind in [
        ReplacementKind::Exact,
        ReplacementKind::CaseInsensitive,
        ReplacementKind::Regex,
    ] {
        let result = ReplacementRule::new(RuleId::new("r"), "", "anything", kind);
        assert_eq!(result.unwrap_err().kind, ErrorKind::Validation, "{kind:?}");
    }
}

#[test]
fn a_replacement_may_replace_with_nothing() {
    let rule =
        ReplacementRule::new(RuleId::new("r"), "tipo assim", "", ReplacementKind::Exact).unwrap();
    assert_eq!(rule.pattern, "tipo assim");
    assert_eq!(rule.replacement, "");
    assert!(rule.enabled);
}

#[test]
fn a_replacement_rule_keeps_its_pattern_exactly() {
    let rule = ReplacementRule::new(
        RuleId::new("r"),
        " вопрос ",
        "?",
        ReplacementKind::CaseInsensitive,
    )
    .unwrap();
    assert_eq!(rule.pattern, " вопрос ");
    assert_eq!(rule.kind, ReplacementKind::CaseInsensitive);
}

#[test]
fn the_same_filler_spelling_in_two_languages_is_two_entries() {
    let english = FillerWord::new("um", lang("en"), true);
    let portuguese = FillerWord::new("um", lang("pt"), false);
    assert_ne!(english, portuguese);

    let set: HashSet<FillerWord> = [
        FillerWord::new("um", lang("en"), true),
        FillerWord::new("um", lang("pt"), true),
        FillerWord::new("eh", lang("it"), true),
        FillerWord::new("eh", lang("fr"), true),
        FillerWord::new("eh", lang("fr"), true),
    ]
    .into_iter()
    .collect();
    assert_eq!(set.len(), 4);
}

#[test]
fn a_filler_word_can_be_in_any_script() {
    for (word, tag) in [
        ("ну", "ru"),
        ("음", "ko"),
        ("えーと", "ja"),
        ("嗯", "zh"),
        ("يعني", "ar"),
        ("মানে", "bn"),
    ] {
        let filler = FillerWord::new(word, lang(tag), false);
        assert_eq!(filler.word, word);
        assert_eq!(filler.language, lang(tag));
    }
}

#[test]
fn a_new_filler_is_an_ordinary_word_nowhere_until_told() {
    let filler = FillerWord::new("um", lang("en"), false);
    assert!(filler.ordinary_in.is_empty());
    assert!(!filler.is_builtin);
    let shared = filler.with_ordinary_in([lang("de"), lang("pt")]);
    assert_eq!(shared.ordinary_in, [lang("de"), lang("pt")]);
    assert_eq!(shared.word, "um");
}
