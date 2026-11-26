use platform_macos::{TypingEdit, typing_edit};
use unicode_segmentation::UnicodeSegmentation;

/// Applies `edit` to a screen buffer whose backspace removes one extended grapheme cluster.
fn apply_edit(shown: &str, edit: TypingEdit<'_>) -> String {
    let mut clusters: Vec<&str> = shown.graphemes(true).collect();
    assert!(
        edit.backspaces <= clusters.len(),
        "edit asked for {} backspaces on {} clusters",
        edit.backspaces,
        clusters.len()
    );
    clusters.truncate(clusters.len() - edit.backspaces);
    let mut result = clusters.concat();
    result.push_str(edit.insert);
    result
}

/// Checks the exact edit, that applying it reaches `next`, and that no smaller edit exists.
fn assert_edit(shown: &str, next: &str, expected_backspaces: usize, expected_insert: &str) {
    let edit = typing_edit(shown, next);
    assert_eq!(
        edit,
        TypingEdit {
            backspaces: expected_backspaces,
            insert: expected_insert,
        },
        "shown={shown:?} next={next:?}"
    );
    assert_eq!(
        apply_edit(shown, edit),
        next,
        "shown={shown:?} next={next:?}"
    );

    if edit.backspaces > 0 && !edit.insert.is_empty() {
        let shown_clusters: Vec<&str> = shown.graphemes(true).collect();
        let first_removed = shown_clusters[shown_clusters.len() - edit.backspaces];
        let first_inserted = edit.insert.graphemes(true).next().unwrap();
        assert_ne!(
            first_removed, first_inserted,
            "shared prefix cluster {first_removed:?} was unnecessarily deleted"
        );
    }
}

#[test]
fn empty_and_identical_texts_need_expected_edits() {
    let empty = typing_edit("", "");
    assert!(empty.is_empty());
    assert_edit("", "", 0, "");

    let same = typing_edit("你好 hello 👨‍👩‍👧‍👦 e\u{0301}\n", "你好 hello 👨‍👩‍👧‍👦 e\u{0301}\n");
    assert!(same.is_empty());

    assert_edit("", "hello", 0, "hello");
    assert_edit("", "你好世界", 0, "你好世界");
    assert_edit("", "👨‍👩‍👧‍👦\n", 0, "👨‍👩‍👧‍👦\n");

    assert_edit("hello", "", 5, "");
    assert_edit("你好世界", "", 4, "");
    assert_edit("a👨‍👩‍👧‍👦e\u{0301}\n", "", 4, "");
}

#[test]
fn extending_only_types_without_backspacing() {
    assert_edit("hello", "hello world", 0, " world");
    assert_edit("你好", "你好世界！", 0, "世界！");
    assert_edit("Hi ", "Hi 👋🏽", 0, "👋🏽");
    assert_edit("line1", "line1\nline2", 0, "\nline2");
}

#[test]
fn shortening_only_backspaces_without_typing() {
    assert_edit("hello world", "hello", 6, "");
    assert_edit("你好世界！", "你好", 3, "");
    assert_edit("line1\nline2", "line1", 6, "");
}

#[test]
fn completely_different_texts_replace_everything() {
    assert_edit("hello", "world", 5, "world");
    assert_edit("早上好", "晚安", 3, "晚安");
    assert_edit("English", "中文", 7, "中文");
    assert_edit("中文", "English", 2, "English");
}

#[test]
fn english_and_chinese_keep_longest_shared_prefix() {
    assert_edit("hello world", "hello there", 5, "there");
    assert_edit("testing", "tested", 3, "ed");
    assert_edit("你好时候", "你好世界", 2, "世界");
    assert_edit("今天天气真好", "今天天氣很好", 3, "氣很好");
    assert_edit("Hello 语音输入", "Hello 語音輸入", 4, "語音輸入");
}

#[test]
fn emoji_and_zwj_sequences_count_as_single_grapheme_clusters() {
    assert_edit("ok 😀", "ok 🎉", 1, "🎉");

    assert_edit("mic 🎙\u{FE0F}!", "mic 🎙\u{FE0F}?", 1, "?");
    assert_edit("mic 🎙\u{FE0F}", "mic ", 1, "");

    assert_edit("hi 👋🏽", "hi 👋", 1, "👋");
    assert_edit("hi 👋", "hi 👋🏽", 1, "👋🏽");

    let family = "👨\u{200D}👩\u{200D}👧\u{200D}👦";
    assert_edit(family, "", 1, "");
    assert_edit(&format!("hi {family} ok"), &format!("hi {family}!"), 3, "!");
    assert_edit("hi 👨", &format!("hi {family}"), 1, family);
    assert_edit(&format!("hi {family}"), "hi 👨", 1, "👨");

    let coder = "👩\u{200D}💻";
    let rainbow_flag = "🏳\u{FE0F}\u{200D}🌈";
    assert_edit(
        &format!("a{coder}{rainbow_flag}"),
        &format!("a{coder}"),
        1,
        "",
    );
    assert_edit(&format!("a{coder}{rainbow_flag}"), "a", 2, "");

    assert_edit("flag 🇺🇸", "flag 🇯🇵", 1, "🇯🇵");
}

#[test]
fn combining_diacritical_marks_stay_attached_to_their_base_letter() {
    let decomposed = "cafe\u{0301}";
    let precomposed = "caf\u{00E9}";

    assert_edit(decomposed, "", 4, "");
    assert_edit(decomposed, "cafe", 1, "e");
    assert_edit("cafe", decomposed, 1, "e\u{0301}");
    assert_edit("cafe\u{0301}!", "cafe\u{0301}?", 1, "?");
    assert_edit("xa\u{0301}\u{0327}y", "xby", 2, "by");
    assert_edit(precomposed, decomposed, 1, "e\u{0301}");
}

#[test]
fn spaces_and_newlines_are_counted_accurately() {
    assert_edit("  hello", " hello", 6, "hello");
    assert_edit("a  b", "a b", 2, "b");
    assert_edit("word ", "word", 1, "");
    assert_edit("a\u{00A0}b", "a b", 2, " b");
    assert_edit("a\tb", "a  b", 2, "  b");

    assert_edit("first\nsecond", "first\nthird", 6, "third");
    assert_edit("first\nsecond", "first second", 7, " second");
    assert_edit("a\n\nb", "a\nb", 2, "b");

    assert_edit("a\r\nb", "a", 2, "");
    assert_edit("a\r\n", "a\r", 1, "\r");
    assert_edit("a\r\nb", "a\r\nc", 1, "c");
}

#[test]
fn rewriting_only_pending_segment_never_deletes_committed_stable_prefix() {
    let updates: &[(&str, &str)] = &[
        ("", "你"),
        ("", "你好世"),
        ("你好", "时候"),
        ("你好", "世界 👋🏽"),
        ("你好世界 ", "cafe\u{0301}"),
        ("你好世界 ", "café\n下一行"),
        ("你好世界 café\n下一行", ""),
    ];

    let mut screen = String::new();
    let mut committed = String::new();
    let mut shown_tail = String::new();

    for &(stable, pending) in updates {
        let newly_committed = stable.strip_prefix(&committed).expect("stable only grows");
        let next_tail = format!("{newly_committed}{pending}");
        let edit = typing_edit(&shown_tail, &next_tail);

        assert!(
            edit.backspaces <= shown_tail.graphemes(true).count(),
            "must never backspace past the uncommitted tail into committed text"
        );

        screen = apply_edit(&screen, edit);
        let expected_screen = format!("{stable}{pending}");
        assert_eq!(screen, expected_screen);
        assert!(screen.starts_with(stable));

        committed = stable.to_owned();
        shown_tail = pending.to_owned();
    }

    assert_eq!(screen, "你好世界 café\n下一行");
}
