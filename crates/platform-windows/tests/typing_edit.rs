use platform_windows::{TypingEdit, grapheme_utf16_chunks, typing_edit};
use unicode_segmentation::UnicodeSegmentation;

/// Simulates a text field whose backspace removes one extended grapheme cluster.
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
fn empty_identical_extending_and_shortening_edits() {
    assert!(typing_edit("", "").is_empty());
    assert!(typing_edit("你好 hello 👨‍👩‍👧‍👦 e\u{0301}\n", "你好 hello 👨‍👩‍👧‍👦 e\u{0301}\n").is_empty());

    assert_edit("", "你好世界", 0, "你好世界");
    assert_edit("hello", "hello world", 0, " world");
    assert_edit("你好", "你好世界！", 0, "世界！");
    assert_edit("a👨‍👩‍👧‍👦e\u{0301}\n", "", 4, "");
    assert_edit("你好世界！", "你好", 3, "");
    assert_edit("你好时候", "你好世界", 2, "世界");
    assert_edit("abc", "xy", 3, "xy");
}

#[test]
fn emoji_zwj_flags_combining_marks_and_crlf_count_as_single_clusters() {
    assert_edit("ok 😀", "ok 🎉", 1, "🎉");
    assert_edit("hi 👋🏽", "hi 👋", 1, "👋");
    assert_edit("hi 👋", "hi 👋🏽", 1, "👋🏽");
    assert_edit("flag 🇺🇸", "flag 🇯🇵", 1, "🇯🇵");

    let family = "👨\u{200D}👩\u{200D}👧\u{200D}👦";
    assert_edit(family, "", 1, "");
    assert_edit(&format!("hi {family} ok"), &format!("hi {family}!"), 3, "!");
    assert_edit("hi 👨", &format!("hi {family}"), 1, family);

    let decomposed = "cafe\u{0301}";
    assert_edit(decomposed, "", 4, "");
    assert_edit(decomposed, "cafe", 1, "e");
    assert_edit("cafe", decomposed, 1, "e\u{0301}");

    assert_edit("a\r\nb", "a", 2, "");
    assert_edit("first\nsecond", "first\nthird", 6, "third");
}

#[test]
fn streaming_rewrites_never_delete_past_pending_tail() {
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
        assert!(edit.backspaces <= shown_tail.graphemes(true).count());
        screen = apply_edit(&screen, edit);
        assert_eq!(screen, format!("{stable}{pending}"));
        assert!(screen.starts_with(stable));
        committed = stable.to_owned();
        shown_tail = pending.to_owned();
    }
    assert_eq!(screen, "你好世界 café\n下一行");
}

#[test]
fn utf16_chunking_keeps_graphemes_and_surrogate_pairs_intact() {
    assert!(grapheme_utf16_chunks("", 64).is_empty());

    let family = "👨\u{200D}👩\u{200D}👧\u{200D}👦";
    let text = format!("{}{family}!", "a".repeat(15));
    let chunks = grapheme_utf16_chunks(&text, 20);
    let decoded: Vec<String> = chunks
        .iter()
        .map(|chunk| String::from_utf16(chunk).expect("valid UTF-16 without split surrogates"))
        .collect();
    assert_eq!(decoded, ["a".repeat(15), format!("{family}!")]);

    let surrogates = "x😀😀😀";
    for limit in [1, 2, 3, 4] {
        let chunks = grapheme_utf16_chunks(surrogates, limit);
        let reassembled: String = chunks
            .iter()
            .map(|chunk| {
                assert!(chunk.len() <= limit.max(2));
                String::from_utf16(chunk).expect("surrogate pair must stay intact")
            })
            .collect();
        assert_eq!(reassembled, surrogates);
    }

    let oversized = format!("e{}", "\u{0301}".repeat(25));
    let chunks = grapheme_utf16_chunks(&oversized, 10);
    assert!(chunks.len() >= 3);
    let reassembled: String = chunks
        .iter()
        .map(|chunk| {
            assert!(chunk.len() <= 10);
            String::from_utf16(chunk).unwrap()
        })
        .collect();
    assert_eq!(reassembled, oversized);
}
