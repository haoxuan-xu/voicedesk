mod support;

use dictation_types::{FillerWord, Language};
use support::lang;

fn filler(word: &str, tag: &str) -> FillerWord {
    FillerWord::new(word, lang(tag), false)
}

/// `spec` lists the languages the text is in, joined by `+`.
fn remove_fillers(text: &str, spec: &str, fillers: &[FillerWord]) -> String {
    let languages: Vec<Language> = spec.split('+').map(lang).collect();
    text::remove_fillers(text, &languages, &[], fillers)
}

#[test]
fn a_custom_filler_in_any_script_goes_as_a_whole_word() {
    let fillers = [
        filler("ну", "ru"),
        filler("えーと", "ja"),
        filler("basically", "en"),
    ];
    for (heard, spec, meant) in [
        ("ну, давай начнём", "ru", "давай начнём"),
        ("Это ну очень важно", "ru", "Это очень важно"),
        ("Нужно идти", "ru", "Нужно идти"),
        ("えーと、明日行きます", "ja", "明日行きます"),
        ("明日えーと行きます", "ja", "明日行きます"),
        ("It is basically done", "en", "It is done"),
    ] {
        assert_eq!(remove_fillers(heard, spec, &fillers), meant, "{heard}");
    }
}

#[test]
fn a_filler_goes_for_a_user_of_its_language_unless_it_is_a_word_in_another_of_theirs() {
    let plain = [filler("um", "en")];
    let shared = [filler("um", "en").with_ordinary_in([lang("pt")])];
    assert_eq!(remove_fillers("I um agree", "en", &plain), "I agree");
    assert_eq!(
        remove_fillers("Tenho um carro", "pt", &plain),
        "Tenho um carro"
    );
    assert_eq!(
        remove_fillers("Tenho um carro", "pt+en", &shared),
        "Tenho um carro"
    );
    assert_eq!(remove_fillers("I um agree", "en+fr", &shared), "I agree");
}

#[test]
fn a_longer_filler_goes_as_one_before_its_shorter_part() {
    let fillers = [filler("you", "en"), filler("you know", "en")];
    assert_eq!(
        remove_fillers("Well you know it works", "en", &fillers),
        "Well it works"
    );
}

#[test]
fn an_attached_mark_or_joiner_continues_a_word() {
    let hindi = [filler("बस", "hi")];
    assert_eq!(
        remove_fillers("मेरा बस्ता यहाँ है", "hi", &hindi),
        "मेरा बस्ता यहाँ है"
    );
    assert_eq!(remove_fillers("बस, चलो", "hi", &hindi), "चलो");
    let persian = [filler("خب", "fa")];
    assert_eq!(
        remove_fillers("خب\u{200C}تر", "fa", &persian),
        "خب\u{200C}تر"
    );
}

#[test]
fn a_hyphenated_word_holding_a_filler_keeps_it() {
    let fillers = [filler("ну", "ru")];
    assert_eq!(
        remove_fillers("Ну-ка, покажи", "ru", &fillers),
        "Ну-ка, покажи"
    );
}

#[test]
fn a_blank_filler_takes_out_nothing() {
    let fillers = [filler("  ", "en")];
    assert_eq!(
        remove_fillers("Nothing  goes", "en", &fillers),
        "Nothing  goes"
    );
}

#[test]
fn spaces_around_a_spaced_word_stay_when_unspaced_text_is_on_the_other_side() {
    let fillers = [filler("嗯", "zh"), filler("um", "en")];
    assert_eq!(
        remove_fillers("嗯我们用 um email 嗯写", "zh+en", &fillers),
        "我们用 email 写"
    );
    assert_eq!(
        remove_fillers("我觉得 um 这个可以", "zh+en", &fillers),
        "我觉得这个可以"
    );
}

#[test]
fn a_long_text_with_many_fillers_is_cleaned_without_rescanning_from_the_start() {
    let fillers = [filler("嗯", "zh"), filler("um", "en")];
    let heard = "我们今天嗯讨论一下 um 方案，".repeat(400);
    let meant = "我们今天讨论一下方案，".repeat(400);
    let started = std::time::Instant::now();
    assert_eq!(remove_fillers(&heard, "zh+en", &fillers), meant);
    assert!(
        started.elapsed() < std::time::Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn a_hesitation_sound_goes_wherever_it_stands_in_unspaced_text() {
    let fillers = [filler("嗯", "zh"), filler("呃", "zh")];
    for (heard, meant) in [
        ("嗯，我觉得可以", "我觉得可以"),
        ("我呃觉得可以", "我觉得可以"),
        ("我觉得嗯嗯可以", "我觉得可以"),
        ("我觉得，嗯。", "我觉得。"),
        ("今天开会，呃大家到了", "今天开会，大家到了"),
        ("我买了苹果、嗯、香蕉", "我买了苹果、香蕉"),
        ("今天，嗯，呃，我们开会", "今天，我们开会"),
        ("嗯。", ""),
        ("好的。嗯。", "好的。"),
        ("好的\n嗯\n下一件事", "好的\n\n下一件事"),
    ] {
        assert_eq!(remove_fillers(heard, "zh", &fillers), meant, "{heard}");
    }
}
