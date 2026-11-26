//! Text with any Chinese in it keeps full-width marks, whole English sentences take their own; the
//! other scripts follow from the same rule, by whether a script spaces its words or has sentence
//! marks of its own.

use text::fit_punctuation;

#[test]
fn a_whole_english_sentence_takes_its_own_marks() {
    assert_eq!(fit_punctuation("hello hello。"), "hello hello.");
    assert_eq!(
        fit_punctuation("Hello。This is my computer？"),
        "Hello. This is my computer?"
    );
    assert_eq!(
        fit_punctuation("Stay hungry，stay foolish。"),
        "Stay hungry, stay foolish."
    );
    assert_eq!(fit_punctuation("Hola，¿qué tal？"), "Hola, ¿qué tal?");
}

#[test]
fn a_chinese_sentence_keeps_its_marks_with_english_in_it() {
    assert_eq!(
        fit_punctuation("核磁共振成像（NMRI）是什么原理都不知道？JFGI！"),
        "核磁共振成像（NMRI）是什么原理都不知道？JFGI！"
    );
    assert_eq!(fit_punctuation("hello，你好呀。"), "hello，你好呀。");
    assert_eq!(
        fit_punctuation("今天用 Python，明天用 Rust。"),
        "今天用 Python，明天用 Rust。"
    );
}

#[test]
fn other_spaced_scripts_take_the_same_marks() {
    assert_eq!(fit_punctuation("Привет，как дела？"), "Привет, как дела?");
    assert_eq!(fit_punctuation("Bonjour。Ça va？"), "Bonjour. Ça va?");
    assert_eq!(
        fit_punctuation("안녕하세요，반갑습니다。"),
        "안녕하세요, 반갑습니다."
    );
}

#[test]
fn only_clause_endings_take_a_space_after() {
    assert_eq!(fit_punctuation("Hello（world）"), "Hello(world)");
    assert_eq!(fit_punctuation("Meet at 10：30。"), "Meet at 10:30.");
    assert_eq!(
        fit_punctuation("a well－known fact。"),
        "a well-known fact."
    );
    assert_eq!(fit_punctuation("It costs ＄5。"), "It costs $5.");
    assert_eq!(
        fit_punctuation("I have cats，2 of them。"),
        "I have cats, 2 of them."
    );
}

#[test]
fn scripts_with_marks_of_their_own_are_left_alone() {
    assert_eq!(fit_punctuation("Բարեւ？"), "Բարեւ？");
    assert_eq!(fit_punctuation("مرحبا？"), "مرحبا？");
    assert_eq!(fit_punctuation("नमस्ते？"), "नमस्ते？");
}

#[test]
fn japanese_and_thai_keep_their_marks_too() {
    assert_eq!(
        fit_punctuation("こんにちは、Tokyo。"),
        "こんにちは、Tokyo。"
    );
    assert_eq!(fit_punctuation("สวัสดี Bangkok。"), "สวัสดี Bangkok。");
}

#[test]
fn half_width_marks_are_left_alone() {
    assert_eq!(
        fit_punctuation("Hello, world. 你好。"),
        "Hello, world. 你好。"
    );
}
