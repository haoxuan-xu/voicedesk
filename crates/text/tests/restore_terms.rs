use dictation_types::{Term, TermId, TermKind, TermSource};
use text::restore_terms;

fn term(id: &str, canonical: &str, aliases: &[&str]) -> Term {
    Term::new(TermId::new(id), canonical, TermKind::ProperNoun, None)
        .unwrap()
        .with_aliases(aliases.iter().copied())
}

fn learned_term(id: &str, canonical: &str, aliases: &[&str]) -> Term {
    Term::new(TermId::new(id), canonical, TermKind::Word, None)
        .unwrap()
        .with_source(TermSource::Learned)
        .with_aliases(aliases.iter().copied())
}

#[test]
fn restores_aliases_in_chinese_without_whitespace_splitting() {
    let terms = vec![
        term("1", "张伟", &["章伟", "张维"]),
        term("2", "杭州市余杭区", &["余行区"]),
    ];
    assert_eq!(
        restore_terms("今天和章伟在余行区开会，张维也会来。", &terms),
        "今天和张伟在杭州市余杭区开会，张伟也会来。"
    );
    assert_eq!(restore_terms("2026-章伟-会议", &terms), "2026-张伟-会议");
}

#[test]
fn restores_english_case_and_multiword_aliases_on_whole_word_boundaries() {
    let terms = vec![
        term("1", "Go", &[]),
        term("2", "PostgreSQL", &["postgres", "post gres"]),
        term("3", "VoiceDeck", &["say so"]),
        term("4", "Node.js", &["nodejs", "node js"]),
    ];
    assert_eq!(
        restore_terms(
            "I use go and post  gres with say so, not going or cargo or postgresqls.",
            &terms
        ),
        "I use Go and PostgreSQL with VoiceDeck, not going or cargo or postgresqls."
    );
    assert_eq!(
        restore_terms("Run (nodejs) or node js; say so's docs.", &terms),
        "Run (Node.js) or Node.js; VoiceDeck's docs."
    );
    assert_eq!(
        restore_terms("well-go and pre-postgres stay untouched", &terms),
        "well-go and pre-postgres stay untouched"
    );
}

#[test]
fn restores_mixed_chinese_and_english_text_with_and_without_spaces() {
    let terms = vec![
        term("1", "VoiceDeck", &["赛索", "say so"]),
        term("2", "PostgreSQL", &["postgres", "波斯特"]),
        term("3", "微信Pay", &["微信配", "wechat pay"]),
        term("4", "C++", &["c plus plus"]),
    ];
    assert_eq!(
        restore_terms(
            "今天用voicedeck写文档，也把赛索接入了postgres和波斯特。",
            &terms
        ),
        "今天用VoiceDeck写文档，也把VoiceDeck接入了PostgreSQL和PostgreSQL。"
    );
    assert_eq!(
        restore_terms("支持微信配和wechat pay，底层用c plus plus编写。", &terms),
        "支持微信Pay和微信Pay，底层用C++编写。"
    );
    assert_eq!(
        restore_terms("今天用myvoicedeck写文档", &terms),
        "今天用myvoicedeck写文档"
    );
}

#[test]
fn restores_other_unspaced_and_case_folding_scripts_without_hardcoding_languages() {
    let terms = vec![
        term("1", "東京", &["とうきょう"]),
        term("2", "กรุงเทพ", &["กทม"]),
        term("3", "Straße", &[]),
        term("4", "İstanbul", &[]),
        term("5", "Москва", &["масква"]),
        term("6", "Οδυσσέας", &[]),
        term("7", "São Paulo", &["sampa"]),
    ];
    assert_eq!(
        restore_terms("明日はとうきょうに行きます", &terms),
        "明日は東京に行きます"
    );
    assert_eq!(restore_terms("ไปกทมพรุ่งนี้", &terms), "ไปกรุงเทพพรุ่งนี้");
    assert_eq!(
        restore_terms("DIE STRASSE IN ISTANBUL UND МАСКВА.", &terms),
        "DIE Straße IN İstanbul UND Москва."
    );
    assert_eq!(
        restore_terms("ΟΔΥΣΣΈΑΣ visited sampa.", &terms),
        "Οδυσσέας visited São Paulo."
    );
}

#[test]
fn longest_match_wins_and_single_pass_avoids_chained_rewrites() {
    let terms = vec![
        term("1", "React.js", &["react"]),
        term("2", "React Native", &["rn"]),
        term("3", "OpenAI", &["open ai"]),
        term("4", "Open", &[]),
    ];
    assert_eq!(
        restore_terms("Use react native, rn, open ai, and open.", &terms),
        "Use React Native, React Native, OpenAI, and Open."
    );
}

#[test]
fn disabled_terms_empty_inputs_and_combining_marks_are_handled_safely() {
    let mut disabled = term("1", "VoiceDeck", &["赛索"]);
    disabled.enabled = false;
    let letter = term("2", "E", &[]);
    let terms = vec![disabled, letter];

    assert_eq!(restore_terms("今天用赛索", &terms), "今天用赛索");
    assert_eq!(restore_terms("", &terms), "");
    assert_eq!(restore_terms("hello", &[]), "hello");
    assert_eq!(restore_terms("e\u{0307} and e", &terms), "e\u{0307} and E");
}

#[test]
fn canonical_spelling_takes_precedence_over_another_terms_alias() {
    let zhang_xiaowei = term("1", "张小伟", &["章小卫"]);
    let zhang_xiaowei_alt = term("2", "章小卫", &[]);

    for terms in [
        vec![zhang_xiaowei.clone(), zhang_xiaowei_alt.clone()],
        vec![zhang_xiaowei_alt, zhang_xiaowei.clone()],
    ] {
        assert_eq!(
            restore_terms("今天和章小卫、张小伟一起开会。", &terms),
            "今天和章小卫、张小伟一起开会。"
        );
    }

    assert_eq!(
        restore_terms("今天和章小卫开会。", &[zhang_xiaowei]),
        "今天和张小伟开会。"
    );

    let golang = term("3", "GoLang", &["go"]);
    let go = term("4", "Go", &[]);
    assert_eq!(
        restore_terms("Use Go and go today.", &[golang, go]),
        "Use Go and Go today."
    );
}

#[test]
fn unspaced_aliases_prevent_cross_word_corruption_regardless_of_term_source() {
    let fp_cases: &[(&str, &str, &[&str])] = &[
        (
            "已学",
            "以学",
            &[
                "可以学习",
                "我们可以学一下",
                "所以学会了",
                "以学习为主",
                "你可以学。",
                "以后可以学着做",
                "我可以学英语",
                "可以学完",
                "还可以学习一下",
                "所以学不会",
                "可以学吗",
                "不可以学一下",
                "不可以学习",
                "不可以学。",
                "绝不可以学坏",
                "都可以学着做",
                "也可以学一学",
                "这是可以学的",
            ],
        ),
        (
            "未学",
            "为学",
            &["因为学习很重要", "认为学生应该休息", "作为学生要努力"],
        ),
        ("张伟", "章伟", &["文章伟大", "这篇文章伟岸", "规章伟大"]),
        ("张伟", "张维", &["主张维护权益", "紧张维修设备"]),
        ("苹果", "平果", &["水平果然很高", "和平果实"]),
        ("VoiceDeck", "赛索", &["比赛索要门票"]),
        ("本聊", "本料", &["日本料理を食べます"]),
        ("慶大", "京大", &["東京大学に行きます"]),
        ("官で", "館で", &["図書館で本を読みます"]),
        ("高知", "工知", &["今日は人工知能の会議"]),
        ("浮き", "うき", &["明日はとうきょうに行きます"]),
        ("外", "スト", &["新しいテストを実行します"]),
        ("ทดลอง", "เทศไ", &["ประเทศไทยสวยงาม"]),
        ("สวย", "ยสวย", &["ประเทศไทยสวยงาม"]),
        ("စမ်းသပ်", "သာစ", &["မြန်မာဘာသာစကား"]),
    ];

    for source in [TermSource::Learned, TermSource::Manual] {
        for &(canonical, alias, inputs) in fp_cases {
            let entry = Term::new(TermId::new("1"), canonical, TermKind::Word, None)
                .unwrap()
                .with_source(source)
                .with_aliases([alias]);
            for &input in inputs {
                assert_eq!(
                    restore_terms(input, std::slice::from_ref(&entry)),
                    input,
                    "unexpected rewrite for source={source:?} alias={alias}->{canonical} on {input}"
                );
            }
        }
    }
}

#[test]
fn unspaced_aliases_restore_genuine_misrecognitions_across_scripts_and_sources() {
    let tp_cases: &[(&str, &str, &str, &str)] = &[
        ("已学", "以学", "以学", "已学"),
        ("已学", "以学", "以学单词列表", "已学单词列表"),
        ("已学", "以学", "以学课程", "已学课程"),
        ("已学", "以学", "显示以学列表", "显示已学列表"),
        ("已学", "以学", "未学和以学", "未学和已学"),
        ("已学", "以学", "查看以学内容", "查看已学内容"),
        ("已学", "以学", "（以学）、未学", "（已学）、未学"),
        ("已学", "以学", "2026-以学-列表", "2026-已学-列表"),
        ("张伟", "章伟", "今天和章伟开会", "今天和张伟开会"),
        ("张伟", "章伟", "我和章伟。", "我和张伟。"),
        ("张伟", "章伟", "章伟说", "张伟说"),
        ("张伟", "章偉", "今天和章偉開會", "今天和张伟開會"),
        (
            "张小伟",
            "章小卫",
            "今天和章小卫开会。",
            "今天和张小伟开会。",
        ),
        ("张伟", "张卫", "今天找张卫。", "今天找张伟。"),
        ("苹果", "平果", "今天去平果店", "今天去苹果店"),
        ("苹果", "平果", "今天去平果店买电脑", "今天去苹果店买电脑"),
        (
            "声说",
            "赛搜",
            "先打开赛搜，再开始录音",
            "先打开声说，再开始录音",
        ),
        (
            "PostgreSQL",
            "波斯特",
            "把赛索接入了postgres和波斯特。",
            "把赛索接入了postgres和PostgreSQL。",
        ),
        (
            "東京",
            "とうきょう",
            "明日はとうきょうに行きます",
            "明日は東京に行きます",
        ),
        (
            "京都",
            "きょうと",
            "週末にきょうとへ行きます",
            "週末に京都へ行きます",
        ),
        (
            "知能",
            "知脳",
            "今日は人工知脳の会議",
            "今日は人工知能の会議",
        ),
        (
            "VoiceDeck",
            "サイソー",
            "毎日サイソーで音声入力をしています",
            "毎日VoiceDeckで音声入力をしています",
        ),
        ("กรุงเทพ", "กทม", "ไปกทมพรุ่งนี้", "ไปกรุงเทพพรุ่งนี้"),
        ("ผล", "พล", "ไปซื้อพลไม้", "ไปซื้อผลไม้"),
    ];

    for source in [TermSource::Learned, TermSource::Manual] {
        for &(canonical, alias, input, expected) in tp_cases {
            let entry = Term::new(TermId::new("1"), canonical, TermKind::Word, None)
                .unwrap()
                .with_source(source)
                .with_aliases([alias]);
            assert_eq!(
                restore_terms(input, std::slice::from_ref(&entry)),
                expected,
                "failed restore for source={source:?} alias={alias}->{canonical} on {input}"
            );
        }
    }

    let manual_alias = term("9", "张小伟", &["章小卫"]);
    let learned_canonical = learned_term("10", "章小卫", &[]);
    assert_eq!(
        restore_terms("今天和章小卫开会。", &[manual_alias, learned_canonical]),
        "今天和章小卫开会。"
    );

    let mixed = vec![learned_term("6", "已学App", &["以学app"])];
    assert_eq!(restore_terms("可以学app", &mixed), "可以学app");
    assert_eq!(restore_terms("以学appx", &mixed), "以学appx");
    assert_eq!(restore_terms("以学app很方便", &mixed), "已学App很方便");

    let spaced = vec![learned_term("7", "Kubernetes", &["kubernetis"])];
    assert_eq!(
        restore_terms("Use kubernetis, not mykubernetis or kubernetisx.", &spaced),
        "Use Kubernetes, not mykubernetis or kubernetisx."
    );
}

fn benchmark_fixture() -> (&'static str, &'static str, Vec<Term>) {
    let text = concat!(
        "今天下午整理词典的时候发现可以学习很多新用法，我们可以学一下怎么更稳妥地处理语音识别后的文本。",
        "现在显示以学单词列表，不是未学列表，点击右上角按钮还能把以学单词列表导出成表格。",
        "以前大家总觉得以学习为主就不用管边界问题，结果所以学会了以后反而经常出现误替换，你可以学。",
        "另外今天去平果店买电脑的时候顺便找张卫聊了会儿，他说今天和章伟开会前先打开赛搜再录音会更顺手。",
        "最后再确认一遍，以学课程和正常句子里的可以学习必须区分开来。"
    );
    let expected = concat!(
        "今天下午整理词典的时候发现可以学习很多新用法，我们可以学一下怎么更稳妥地处理语音识别后的文本。",
        "现在显示已学单词列表，不是未学列表，点击右上角按钮还能把已学单词列表导出成表格。",
        "以前大家总觉得以学习为主就不用管边界问题，结果所以学会了以后反而经常出现误替换，你可以学。",
        "另外今天去苹果店买电脑的时候顺便找张伟聊了会儿，他说今天和张伟开会前先打开声说再录音会更顺手。",
        "最后再确认一遍，已学课程和正常句子里的可以学习必须区分开来。"
    );
    let mut terms = vec![
        learned_term("0", "已学", &["以学"]),
        learned_term("1", "苹果", &["平果"]),
        learned_term("2", "张伟", &["张卫", "章伟"]),
        learned_term("3", "声说", &["赛搜"]),
    ];
    for idx in 4..50 {
        let canonical = format!("术语{}", char::from_u32(0x4E00 + idx as u32).unwrap());
        let alias = format!("错词{}", char::from_u32(0x4E00 + idx as u32).unwrap());
        terms.push(learned_term(&idx.to_string(), &canonical, &[&alias]));
    }
    (text, expected, terms)
}

#[test]
fn restores_200_char_unspaced_text_with_50_learned_terms_accurately() {
    let (text, expected, terms) = benchmark_fixture();
    assert!(text.chars().count() >= 200);
    assert_eq!(terms.len(), 50);
    assert_eq!(restore_terms(text, &terms), expected);
}

#[test]
#[ignore = "timing benchmark; run explicitly with -- --ignored --nocapture"]
fn benchmark_restore_terms_200_chars_with_50_learned_terms() {
    use std::time::{Duration, Instant};

    let (text, expected, terms) = benchmark_fixture();
    let first_start = Instant::now();
    assert_eq!(restore_terms(text, &terms), expected);
    let first_elapsed = first_start.elapsed();

    const ITERATIONS: u32 = 50;
    let steady_start = Instant::now();
    for _ in 0..ITERATIONS {
        assert_eq!(restore_terms(text, &terms), expected);
    }
    let steady_avg = steady_start.elapsed() / ITERATIONS;

    eprintln!(
        "restore_terms(chars={}, learned_terms={}): first={first_elapsed:?}, steady_avg={steady_avg:?}",
        text.chars().count(),
        terms.len()
    );
    let budget = if cfg!(debug_assertions) {
        Duration::from_millis(200)
    } else {
        Duration::from_millis(10)
    };
    assert!(
        steady_avg < budget,
        "expected millisecond-scale restore_terms for 200 chars + 50 learned terms (budget={budget:?}), got {steady_avg:?}"
    );
}

#[test]
#[ignore = "worst-case timing benchmark; run explicitly with -- --ignored --nocapture"]
fn benchmark_restore_terms_1000_chars_unpunctuated_with_50_same_alias_terms() {
    use std::time::{Duration, Instant};

    let unit = "我们可以学一下怎么可以学习更多实用知识";
    let text: String = unit.repeat(56).chars().take(1000).collect();
    assert_eq!(text.chars().count(), 1000);

    let terms: Vec<Term> = (0..50)
        .map(|idx| {
            let canonical = format!("已学{}", char::from_u32(0x4E00 + idx as u32).unwrap());
            learned_term(&idx.to_string(), &canonical, &["以学"])
        })
        .collect();
    assert_eq!(terms.len(), 50);

    let first_start = Instant::now();
    assert_eq!(restore_terms(&text, &terms), text);
    let first_elapsed = first_start.elapsed();

    const ITERATIONS: u32 = 50;
    let steady_start = Instant::now();
    for _ in 0..ITERATIONS {
        assert_eq!(restore_terms(&text, &terms), text);
    }
    let steady_avg = steady_start.elapsed() / ITERATIONS;

    eprintln!(
        "restore_terms(unpunctuated_chars={}, same_alias_terms={}): first={first_elapsed:?}, steady_avg={steady_avg:?}",
        text.chars().count(),
        terms.len()
    );
    let budget = if cfg!(debug_assertions) {
        Duration::from_millis(200)
    } else {
        Duration::from_millis(10)
    };
    assert!(
        steady_avg < budget,
        "expected linear millisecond-scale restore_terms for 1000 unpunctuated chars + 50 same-alias terms (budget={budget:?}), got {steady_avg:?}"
    );
}
