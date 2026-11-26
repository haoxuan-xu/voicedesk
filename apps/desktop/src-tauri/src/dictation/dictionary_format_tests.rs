use dictation_types::{Language, TermSource};

use super::*;

fn lang(tag: &str) -> Language {
    Language::parse(tag).unwrap()
}

fn line_of(text: &str, needle: &str) -> usize {
    text.lines()
        .enumerate()
        .find_map(|(idx, line)| line.contains(needle).then_some(idx + 1))
        .unwrap_or_else(|| panic!("line containing '{needle}' not found"))
}

#[test]
fn utf8_decoding_accepts_plain_and_bom_and_rejects_other_encodings() {
    let plain = "VoiceDeck\n张伟\n語音工作台\n";
    assert_eq!(decode_utf8_text(plain.as_bytes()), Ok(plain));

    let mut with_bom = b"\xef\xbb\xbf".to_vec();
    with_bom.extend_from_slice(plain.as_bytes());
    assert_eq!(decode_utf8_text(&with_bom), Ok(plain));

    for invalid in [
        &b"\xc4\xe3\xba\xc3"[..],
        &b"\xff\xfeS\x00a\x00"[..],
        &b"\xfe\xff\x00S\x00a"[..],
        &b"S\x00a\x00y\x00s\x00o\x00"[..],
        &b"VoiceDeck\x80"[..],
    ] {
        assert_eq!(
            decode_utf8_text(invalid),
            Err(ImportFileRejectReason::InvalidEncoding)
        );
    }
}

#[test]
fn txt_parsing_ignores_blank_lines_trims_whitespace_and_handles_multilingual_entries() {
    let content = "\n  VoiceDeck  \r\n\t\n  张伟 \n  Qwen3-ASR 语音模型  \r\n   \n  語音工作台 \n";
    let parsed = parse_txt(content);
    assert!(parsed.errors.is_empty());
    let expected = ["VoiceDeck", "张伟", "Qwen3-ASR 语音模型", "語音工作台"];
    assert_eq!(parsed.total_rows, expected.len());
    let words: Vec<&str> = parsed.terms.iter().map(|t| t.canonical.as_str()).collect();
    assert_eq!(words, expected);
    assert!(parsed.terms.iter().all(|t| t.source == TermSource::Manual));
}

#[test]
fn csv_parsing_handles_optional_headers_bom_aliases_languages_and_quoted_fields() {
    let mut bom_csv = b"\xef\xbb\xbf".to_vec();
    bom_csv.extend_from_slice(
        concat!(
            "canonical,aliases,language,source\n",
            "VoiceDeck,say so | 赛索 | SAY SO | voicedeck,en,manual\n",
            "张伟,章伟||张玮,zh_Hans,learned\n",
            "\"Foo, Inc.\",\"foo, inc|Foo \"\"Inc\"\"\",en-US,\n",
            "Qwen3-ASR 语音,千问语音|qwen asr,,manual\n",
        )
        .as_bytes(),
    );
    let decoded = decode_utf8_text(&bom_csv).unwrap();
    let parsed = parse_csv(decoded);
    assert!(parsed.errors.is_empty(), "{:?}", parsed.errors);
    let expected_canonicals = ["VoiceDeck", "张伟", "Foo, Inc.", "Qwen3-ASR 语音"];
    assert_eq!(parsed.total_rows, expected_canonicals.len());
    let actual_canonicals: Vec<&str> = parsed.terms.iter().map(|t| t.canonical.as_str()).collect();
    assert_eq!(actual_canonicals, expected_canonicals);
    assert_eq!(parsed.terms[0].aliases, ["say so", "赛索"]);
    assert_eq!(parsed.terms[0].language, Some(lang("en")));
    assert_eq!(parsed.terms[0].source, TermSource::Manual);
    assert_eq!(parsed.terms[1].aliases, ["章伟", "张玮"]);
    assert_eq!(parsed.terms[1].language, Some(lang("zh-Hans")));
    assert_eq!(parsed.terms[1].source, TermSource::Learned);
    assert_eq!(parsed.terms[2].aliases, ["foo, inc", "Foo \"Inc\""]);
    assert_eq!(parsed.terms[2].language, Some(lang("en-US")));
    assert_eq!(parsed.terms[2].source, TermSource::Manual);
    assert_eq!(
        parsed.terms.last().unwrap().aliases,
        ["千问语音", "qwen asr"]
    );
    assert_eq!(parsed.terms.last().unwrap().language, None);

    let zh_cn_two_col = "写法,别名\nPostgreSQL,波斯特|postgres\n";
    let parsed_cn = parse_csv(zh_cn_two_col);
    assert!(parsed_cn.errors.is_empty());
    assert_eq!(parsed_cn.total_rows, 2);
    assert_eq!(parsed_cn.terms[0].line, 1);
    assert_eq!(parsed_cn.terms[0].canonical, "写法");
    assert_eq!(parsed_cn.terms[0].aliases, ["别名"]);
    assert_eq!(parsed_cn.terms[1].line, 2);
    assert_eq!(parsed_cn.terms[1].canonical, "PostgreSQL");
    assert_eq!(parsed_cn.terms[1].aliases, ["波斯特", "postgres"]);

    let zh_tw_three_col = "寫法,別名,語言\n快速鍵,快捷鍵,zh-Hant-TW\n";
    let parsed_tw = parse_csv(zh_tw_three_col);
    assert_eq!(parsed_tw.total_rows, 2);
    assert_eq!(
        parsed_tw.errors,
        [ImportFormatError {
            line: 1,
            reason: ImportFormatErrorReason::InvalidLanguage,
        }]
    );
    assert_eq!(parsed_tw.terms.len(), 1);
    assert_eq!(parsed_tw.terms[0].line, 2);
    assert_eq!(parsed_tw.terms[0].canonical, "快速鍵");
    assert_eq!(parsed_tw.terms[0].aliases, ["快捷鍵"]);
    assert_eq!(parsed_tw.terms[0].language, Some(lang("zh-Hant-TW")));

    let headerless = "word\nTerm,my alias,ja\n";
    let parsed_plain = parse_csv(headerless);
    assert!(parsed_plain.errors.is_empty());
    assert_eq!(parsed_plain.total_rows, 2);
    assert_eq!(parsed_plain.terms[0].line, 1);
    assert_eq!(parsed_plain.terms[0].canonical, "word");
    assert_eq!(parsed_plain.terms[1].line, 2);
    assert_eq!(parsed_plain.terms[1].canonical, "Term");
    assert_eq!(parsed_plain.terms[1].aliases, ["my alias"]);
    assert_eq!(parsed_plain.terms[1].language, Some(lang("ja")));
}

#[test]
fn csv_parsing_reports_exact_line_numbers_for_every_format_error_kind() {
    let csv = concat!(
        "canonical,aliases,language,source\n",
        "\n",
        ",missing-word,en\n",
        "BadLang,alias,123-bad\n",
        "BadSource,alias,en,imported\n",
        "TooMany,a,en,manual,extra\n",
        "\"Unclosed quote,alias,en\n",
        "Bad\"Quote,alias,en\n",
        "\"Closed\"trailing,alias,en\n",
        "ValidWord,valid alias,zh-Hans,manual\n",
    );
    let parsed = parse_csv(csv);
    assert_eq!(parsed.terms.len(), 1);
    assert_eq!(parsed.terms[0].canonical, "ValidWord");

    let expected_errors = vec![
        ImportFormatError {
            line: line_of(csv, "missing-word"),
            reason: ImportFormatErrorReason::EmptyCanonical,
        },
        ImportFormatError {
            line: line_of(csv, "BadLang"),
            reason: ImportFormatErrorReason::InvalidLanguage,
        },
        ImportFormatError {
            line: line_of(csv, "BadSource"),
            reason: ImportFormatErrorReason::InvalidSource,
        },
        ImportFormatError {
            line: line_of(csv, "TooMany"),
            reason: ImportFormatErrorReason::TooManyColumns,
        },
        ImportFormatError {
            line: line_of(csv, "Unclosed"),
            reason: ImportFormatErrorReason::MalformedCsv,
        },
        ImportFormatError {
            line: line_of(csv, "Bad\"Quote"),
            reason: ImportFormatErrorReason::MalformedCsv,
        },
        ImportFormatError {
            line: line_of(csv, "trailing"),
            reason: ImportFormatErrorReason::MalformedCsv,
        },
    ];
    assert_eq!(parsed.errors, expected_errors);
    assert_eq!(parsed.total_rows, expected_errors.len() + 1);
}
