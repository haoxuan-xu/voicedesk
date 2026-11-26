use text::{last_insertion_char, needs_leading_space};

#[test]
fn spaced_scripts_and_digits_receive_a_leading_space() {
    for (previous, next) in [
        ("Hello", "world"),
        ("Hello.", "World"),
        ("Really?", "Yes"),
        ("Done!", "Next"),
        ("Wait,", "please"),
        ("Note:", "item"),
        ("First;", "second"),
        ("Wait…", "what"),
        ("café", "noir"),
        ("cafe\u{0301}", "noir"),
        ("room", "42"),
        ("42", "rooms"),
        ("1", "2"),
        ("Привет.", "Мир"),
        ("안녕하세요.", "반갑습니다"),
        ("γεια", "σου"),
        ("مرحبا،", "كيف"),
        ("ผมใช้", "email"),
        ("我用 iPhone", "today"),
    ] {
        let last = last_insertion_char(previous).expect("non-empty previous");
        assert!(
            needs_leading_space(last, next),
            "expected leading space between {previous:?} (last={last:?}) and {next:?}"
        );
    }
}

#[test]
fn unspaced_scripts_and_wide_marks_do_not_receive_a_leading_space() {
    for (previous, next) in [
        ("你好", "world"),
        ("你好。", "World"),
        ("你好！", "World"),
        ("你好？", "World"),
        ("你好，", "world"),
        ("こんにちは", "world"),
        ("テスト", "123"),
        ("Hello", "你好"),
        ("Hello.", "你好"),
        ("Hello", "こんにちは"),
        ("你好", "世界"),
        ("第", "3"),
        ("3", "章"),
        ("Ａ", "B"),
        ("A", "１"),
    ] {
        let last = last_insertion_char(previous).expect("non-empty previous");
        assert!(
            !needs_leading_space(last, next),
            "expected no leading space between {previous:?} (last={last:?}) and {next:?}"
        );
    }
}

#[test]
fn whitespace_empty_text_and_non_word_boundaries_do_not_receive_a_leading_space() {
    assert_eq!(last_insertion_char(""), None);
    assert_eq!(last_insertion_char("hello "), Some(' '));
    assert_eq!(last_insertion_char("hello\t"), Some('\t'));
    assert_eq!(last_insertion_char("hello\n"), Some('\n'));

    for (previous, next) in [
        ("hello ", "world"),
        ("hello\t", "world"),
        ("hello\n", "world"),
        ("hello\u{00A0}", "world"),
        ("hello", " world"),
        ("hello", ""),
        ("hello", ". next"),
        ("hello", ")"),
        ("hello(", "world"),
        ("hello-", "world"),
        ("hello/", "path"),
        ("hello\u{200D}", "world"),
        ("hello", "\u{0301}a"),
    ] {
        let last = last_insertion_char(previous).expect("non-empty previous");
        assert!(
            !needs_leading_space(last, next),
            "expected no leading space between {previous:?} (last={last:?}) and {next:?}"
        );
    }
}
