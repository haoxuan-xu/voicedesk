use platform_linux::{TypingEdit, typing_edit};

#[test]
fn identical_and_empty_inputs_need_no_keystrokes() {
    for text in ["", "hello", "你好世界", "café 👨‍👩‍👧‍👦\nline 2"] {
        let edit = typing_edit(text, text);
        assert_eq!(
            edit,
            TypingEdit {
                backspaces: 0,
                insert: "",
            }
        );
        assert!(edit.is_empty());
    }
}

#[test]
fn pure_extensions_and_pure_deletions_match_grapheme_clusters() {
    assert_eq!(
        typing_edit("", "你好"),
        TypingEdit {
            backspaces: 0,
            insert: "你好",
        }
    );
    assert_eq!(
        typing_edit("hello", "hello world"),
        TypingEdit {
            backspaces: 0,
            insert: " world",
        }
    );
    assert_eq!(
        typing_edit("你好世界", "你好"),
        TypingEdit {
            backspaces: 2,
            insert: "",
        }
    );
    assert_eq!(
        typing_edit("a👨‍👩‍👧‍👦e\u{0301}\r\n", ""),
        TypingEdit {
            backspaces: 4,
            insert: "",
        }
    );
}

#[test]
fn combining_marks_skin_tones_flags_and_zwj_clusters_are_never_split() {
    assert_eq!(
        typing_edit("cafe\u{0301}", "cafe\u{0300}"),
        TypingEdit {
            backspaces: 1,
            insert: "e\u{0300}",
        }
    );
    assert_eq!(
        typing_edit("hi 👋🏽", "hi 👋🏿"),
        TypingEdit {
            backspaces: 1,
            insert: "👋🏿",
        }
    );
    assert_eq!(
        typing_edit("🇯🇵🇦🇺", "🇯🇵🇩🇪"),
        TypingEdit {
            backspaces: 1,
            insert: "🇩🇪",
        }
    );
    assert_eq!(
        typing_edit("ok 👨\u{200D}👩\u{200D}👧\u{200D}👦", "ok 🎉"),
        TypingEdit {
            backspaces: 1,
            insert: "🎉",
        }
    );
}
