//! Horizontal whitespace before full-width or East Asian ideographic punctuation is stripped in
//! text written with an unspaced script, while spacing after punctuation, between words of spaced
//! scripts, and in spaced-script text stays intact.

use text::tighten_punctuation;

#[test]
fn strips_space_before_fullwidth_comma_in_chinese_sentences() {
    assert_eq!(
        tighten_punctuation("他受到了新加坡副总理黄根成的欢迎 ，并与……"),
        "他受到了新加坡副总理黄根成的欢迎，并与……"
    );
    assert_eq!(tighten_punctuation("当然 ，这个传统……"), "当然，这个传统……");
}

#[test]
fn preserves_latin_spacing_in_mixed_script_text() {
    assert_eq!(
        tighten_punctuation("我用 iPhone ，很好"),
        "我用 iPhone，很好"
    );
    assert_eq!(
        tighten_punctuation("我用 iPhone 15 Pro ，很好"),
        "我用 iPhone 15 Pro，很好"
    );
    assert_eq!(
        tighten_punctuation("今天用 Python ，明天用 Rust 。"),
        "今天用 Python，明天用 Rust。"
    );
    assert_eq!(
        tighten_punctuation("今天用 Python ， Rust 也不错"),
        "今天用 Python， Rust 也不错"
    );
    assert_eq!(
        tighten_punctuation("我用 iPhone (2024) ，很好"),
        "我用 iPhone (2024)，很好"
    );
    assert_eq!(tighten_punctuation("你好 , world"), "你好 , world");
    assert_eq!(tighten_punctuation("你好 ， world"), "你好， world");
}

#[test]
fn works_for_japanese_and_other_unspaced_scripts() {
    assert_eq!(tighten_punctuation("今日は ，"), "今日は，");
    assert_eq!(
        tighten_punctuation("こんにちは 、Tokyo 。"),
        "こんにちは、Tokyo。"
    );
    assert_eq!(tighten_punctuation("ぁ ！"), "ぁ！");
    assert_eq!(tighten_punctuation("สวัสดี ，Bangkok 。"), "สวัสดี，Bangkok。");
}

#[test]
fn leaves_spaced_script_text_untouched() {
    for sample in [
        "Hello, world.",
        "Hello , world.",
        "Hello ，world",
        "Stay hungry, stay foolish.",
        "Bonjour ! Comment ça va ?",
        "그는 《해리 포터》를 읽었다",
    ] {
        assert_eq!(tighten_punctuation(sample), sample, "{sample:?}");
    }
}

#[test]
fn leaves_already_correct_text_unchanged() {
    for sample in [
        "",
        "   ",
        "他受到了新加坡副总理黄根成的欢迎，并与……",
        "当然，这个传统……",
        "今天用 Python，明天用 Rust。",
        "核磁共振成像（NMRI）是什么原理都不知道？JFGI！",
        "Hello, world. 你好。",
        "你好， world",
        "你好   ",
    ] {
        assert_eq!(tighten_punctuation(sample), sample, "{sample:?}");
    }
}

#[test]
fn strips_multiple_spaces_and_fullwidth_spaces_before_wide_punctuation() {
    assert_eq!(tighten_punctuation("当然   ，这个传统"), "当然，这个传统");
    assert_eq!(
        tighten_punctuation("当然\u{3000}，这个传统"),
        "当然，这个传统"
    );
    assert_eq!(
        tighten_punctuation("当然 \u{3000}\t\u{00A0} ，这个传统"),
        "当然，这个传统"
    );
    assert_eq!(tighten_punctuation("当然\u{3000}\u{3000}。"), "当然。");
    assert_eq!(
        tighten_punctuation("当然\u{3000}这个传统"),
        "当然\u{3000}这个传统"
    );
    assert_eq!(tighten_punctuation("当然\t这个传统"), "当然\t这个传统");
}

#[test]
fn handles_fullwidth_and_ideographic_punctuation_without_touching_ambiguous_or_line_breaks() {
    assert_eq!(
        tighten_punctuation("注意 ：苹果 、香蕉 ；真的吗 ？太好了 ！"),
        "注意：苹果、香蕉；真的吗？太好了！"
    );
    assert_eq!(
        tighten_punctuation("他读了 《三体 》 和 （附注 ）"),
        "他读了《三体》 和（附注）"
    );
    assert_eq!(tighten_punctuation("真的吗 ？ ！"), "真的吗？！");
    assert_eq!(tighten_punctuation("你好 ， "), "你好， ");
    assert_eq!(tighten_punctuation("他说 “hello”"), "他说 “hello”");
    assert_eq!(tighten_punctuation("等待 … 结束"), "等待 … 结束");
    assert_eq!(tighten_punctuation("第一行\n，第二行"), "第一行\n，第二行");
    assert_eq!(
        tighten_punctuation("第一行\r\n，第二行"),
        "第一行\r\n，第二行"
    );
    assert_eq!(
        tighten_punctuation("第一行\n  ，第二行"),
        "第一行\n，第二行"
    );
    assert_eq!(
        tighten_punctuation("第一行  \n，第二行"),
        "第一行  \n，第二行"
    );
}
