mod support;

use dictation_types::Language;
use support::lang;
use text::{TextConfig, remove_fillers};

/// `spec` lists the languages the text is in, joined by `+`; empty when they are not known.
fn cleaned(text: &str, spec: &str) -> String {
    let config = TextConfig::bundled().unwrap();
    let languages: Vec<Language> = spec
        .split('+')
        .filter(|t| !t.is_empty())
        .map(lang)
        .collect();
    remove_fillers(text, &languages, &config.universal_fillers, &config.fillers)
}

fn all_cleaned(cases: &[(&str, &str)], spec: &str) {
    for (heard, meant) in cases {
        assert_eq!(cleaned(heard, spec), *meant, "{heard:?}");
    }
}

#[test]
fn a_sound_that_is_a_word_in_no_language_goes_whatever_the_language() {
    for spec in ["", "en", "zh", "ru+en"] {
        assert_eq!(cleaned("Hmm, I think so", spec), "I think so", "{spec}");
        assert_eq!(cleaned("我觉得 uh 可以", spec), "我觉得可以", "{spec}");
    }
    assert_eq!(cleaned("Хм, давай начнём", "ru"), "Давай начнём");
}

#[test]
fn a_filler_of_one_language_goes_only_from_text_known_to_be_in_it() {
    assert_eq!(cleaned("I um think so", ""), "I um think so");
    assert_eq!(cleaned("I um think so", "en"), "I think so");
    assert_eq!(cleaned("um, eu acho que sim", "pt"), "um, eu acho que sim");
    assert_eq!(cleaned("Ich äh glaube das", "de"), "Ich glaube das");
    assert_eq!(cleaned("Je euh pense", "fr-CA"), "Je pense");
    assert_eq!(cleaned("Tu viens euh ?", "fr"), "Tu viens ?");
}

#[test]
fn a_filler_that_is_a_word_in_another_language_of_the_text_stays() {
    assert_eq!(cleaned("Er kommt um 8 Uhr.", "de+en"), "Er kommt um 8 Uhr.");
    assert_eq!(cleaned("Tenho um carro.", "pt+en"), "Tenho um carro.");
    assert_eq!(cleaned("I um think so", "en+fr"), "I think so");
}

#[test]
fn ordinary_words_are_never_taken_for_fillers() {
    let speech = "那位于我国法律的东西并免于我国的这个纳税权、纳税权、纳税权。如果是政府认为这样做，\
                  那那什么？如果我就是想说，啊，那什么那什么，这个你会不会都过滤掉了？嗯，呃。";
    assert_eq!(cleaned(speech, "zh"), speech);
    all_cleaned(
        &[
            ("I like apples", "I like apples"),
            ("It was, like, huge", "It was, like, huge"),
            ("The bolt is 5 mm long", "The bolt is 5 mm long"),
            ("Take the umbrella", "Take the umbrella"),
            ("Ahmed said yes", "Ahmed said yes"),
        ],
        "en",
    );
}

#[test]
fn a_filler_goes_as_a_whole_word_with_a_comma_or_full_stop_right_after_it() {
    all_cleaned(
        &[
            ("Um, I think we should go", "I think we should go"),
            ("I think um we should", "I think we should"),
            ("apples, um, oranges", "apples, oranges"),
            ("So, um, uh, it works", "So, it works"),
            ("I agree. Hmm.", "I agree."),
            ("I think so uh?", "I think so ?"),
            ("I was thinking um\u{2026}", "I was thinking \u{2026}"),
            ("Yes, um.", "Yes."),
            ("Yes, um. We go", "Yes. We go"),
        ],
        "en",
    );
}

#[test]
fn a_hyphenated_word_is_one_word() {
    all_cleaned(
        &[
            ("Uh-oh, the server is down", "Uh-oh, the server is down"),
            ("Mm-hmm, that's right", "Mm-hmm, that's right"),
        ],
        "en",
    );
}

#[test]
fn a_capitalised_filler_opening_a_sentence_hands_its_capital_on() {
    all_cleaned(
        &[
            ("OK. Um, we start", "OK. We start"),
            ("Wait\u{2026} Uh, maybe", "Wait\u{2026} Maybe"),
            ("Hmm, 3 things", "3 things"),
            ("Um, iPhone is fine.", "iPhone is fine."),
        ],
        "en",
    );
}

#[test]
fn text_without_fillers_comes_back_unchanged() {
    for text in ["", "   ", "Hello, world.", "今天天气很好。", "Привет, мир"] {
        assert_eq!(cleaned(text, "zh+en+ru"), text, "{text:?}");
    }
}
