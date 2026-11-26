use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use dictation_api::DictionaryStore;
use dictation_types::{
    AppError, ErrorKind, FillerWord, Language, ReplacementKind, ReplacementRule, RuleId, Term,
    TermId, TermKind, TermSource,
};
use storage::DictionaryFile;

struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "storage-dictionary-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&path);
        Self(path)
    }

    fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn lang(tag: &str) -> Language {
    Language::parse(tag).unwrap()
}

#[test]
fn terms_persist_across_reopen_with_aliases_source_language_and_order() {
    let folder = Folder::new();
    let path = folder.join("dictionary.db");

    let first = Term::new(TermId::new("t-1"), "PostgreSQL", TermKind::ProperNoun, None)
        .unwrap()
        .with_aliases(["postgres", "波斯特"])
        .with_phonemes("poʊstɡrɛs")
        .with_weight(1.5)
        .with_source(TermSource::Manual);
    let mut second = Term::new(
        TermId::new("t-2"),
        "张伟",
        TermKind::ExactSpelling,
        lang("zh-Hans"),
    )
    .unwrap()
    .with_aliases(["章伟"])
    .with_source(TermSource::Learned);
    second.enabled = false;

    {
        let store = DictionaryFile::open(&path).unwrap();
        store.upsert_term(first.clone()).unwrap();
        store.upsert_term(second.clone()).unwrap();
    }

    let store = DictionaryFile::open(&path).unwrap();
    assert_eq!(
        store.get_term(&TermId::new("t-1")).unwrap(),
        Some(first.clone())
    );
    assert_eq!(
        store.get_term(&TermId::new("t-2")).unwrap(),
        Some(second.clone())
    );
    assert_eq!(store.get_term(&TermId::new("missing")).unwrap(), None);
    assert_eq!(
        store.list_terms().unwrap(),
        vec![second.clone(), first.clone()]
    );

    let updated_first = Term {
        canonical: "PostgreSQL 17".to_owned(),
        aliases: vec!["pg17".to_owned()],
        ..first
    };
    store.upsert_term(updated_first.clone()).unwrap();
    assert_eq!(
        store.list_terms().unwrap(),
        vec![second.clone(), updated_first.clone()]
    );
    assert_eq!(
        store.get_term(&TermId::new("t-1")).unwrap(),
        Some(updated_first)
    );
}

#[test]
fn terms_remove_clear_and_reject_invalid_input() {
    let folder = Folder::new();
    let store = DictionaryFile::open(&folder.join("dictionary.db")).unwrap();

    let a = Term::new(TermId::new("a"), "VoiceDeck", TermKind::Word, None)
        .unwrap()
        .with_aliases(["say so", "赛索"]);
    let b = Term::new(TermId::new("b"), "Kyoto", TermKind::ProperNoun, lang("ja")).unwrap();
    store.upsert_term(a).unwrap();
    store.upsert_term(b).unwrap();

    assert!(store.remove_term(&TermId::new("a")).unwrap());
    assert!(!store.remove_term(&TermId::new("a")).unwrap());
    assert_eq!(store.list_terms().unwrap().len(), 1);

    store.clear_terms().unwrap();
    assert!(store.list_terms().unwrap().is_empty());

    let mut bad = Term::new(TermId::new("ok"), "Valid", TermKind::Word, None).unwrap();
    bad.canonical = "   ".to_owned();
    assert_eq!(
        store.upsert_term(bad).unwrap_err().kind,
        ErrorKind::Validation
    );

    let bad_id = Term::new(TermId::new(""), "Valid", TermKind::Word, None).unwrap();
    assert_eq!(
        store.upsert_term(bad_id).unwrap_err().kind,
        ErrorKind::Validation
    );
}

#[test]
fn replacement_rules_and_filler_words_round_trip() {
    let folder = Folder::new();
    let path = folder.join("dictionary.db");
    let store = DictionaryFile::open(&path).unwrap();

    let r1 = ReplacementRule::new(RuleId::new("r1"), "teh", "the", ReplacementKind::Exact).unwrap();
    let mut r2 = ReplacementRule::new(
        RuleId::new("r2"),
        "\\bfoo\\b",
        "bar",
        ReplacementKind::Regex,
    )
    .unwrap();
    r2.enabled = false;
    store.upsert_rule(r1.clone()).unwrap();
    store.upsert_rule(r2.clone()).unwrap();
    assert_eq!(store.list_rules().unwrap(), vec![r2.clone(), r1.clone()]);

    let r1_updated = ReplacementRule::new(
        RuleId::new("r1"),
        "teh",
        "THE",
        ReplacementKind::CaseInsensitive,
    )
    .unwrap();
    store.upsert_rule(r1_updated.clone()).unwrap();
    assert_eq!(store.list_rules().unwrap(), vec![r2, r1_updated]);
    assert!(store.remove_rule(&RuleId::new("r1")).unwrap());
    assert!(!store.remove_rule(&RuleId::new("r1")).unwrap());
    assert_eq!(store.list_rules().unwrap().len(), 1);

    let f1 = FillerWord::new("um", lang("en"), true).with_ordinary_in([lang("pt"), lang("de")]);
    let f2 = FillerWord::new("um", lang("pt"), false);
    store.add_filler_word(f1.clone()).unwrap();
    store.add_filler_word(f2.clone()).unwrap();
    assert_eq!(store.list_filler_words().unwrap(), vec![f1, f2.clone()]);

    let f1_updated = FillerWord::new("um", lang("en"), false).with_ordinary_in([lang("fr")]);
    store.add_filler_word(f1_updated.clone()).unwrap();
    assert_eq!(
        store.list_filler_words().unwrap(),
        vec![f1_updated, f2.clone()]
    );
    assert!(store.remove_filler_word("um", &lang("en")).unwrap());
    assert!(!store.remove_filler_word("um", &lang("en")).unwrap());
    assert_eq!(store.list_filler_words().unwrap(), vec![f2]);
}

#[test]
fn migrate_terms_once_runs_only_once_even_after_clear_and_rolls_back_on_error() {
    let folder = Folder::new();
    let path = folder.join("dictionary.db");
    let store = DictionaryFile::open(&path).unwrap();

    let err = store
        .migrate_terms_once("legacy-v1", || Err(AppError::storage("corrupted input")))
        .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Storage);

    let inserted = store
        .migrate_terms_once("legacy-v1", || {
            Ok(vec![
                Term::new(TermId::new("m1"), "Older", TermKind::Word, None).unwrap(),
                Term::new(TermId::new("m2"), "Newer", TermKind::Word, None)
                    .unwrap()
                    .with_source(TermSource::Learned),
            ])
        })
        .unwrap();
    assert_eq!(inserted, 2);
    let listed = store.list_terms().unwrap();
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].canonical, "Newer");
    assert_eq!(listed[0].source, TermSource::Learned);
    assert_eq!(listed[1].canonical, "Older");

    store.clear_terms().unwrap();
    let reopened = DictionaryFile::open(&path).unwrap();
    let second = reopened
        .migrate_terms_once("legacy-v1", || {
            panic!("migration builder must not run again once completed")
        })
        .unwrap();
    assert_eq!(second, 0);
    assert!(reopened.list_terms().unwrap().is_empty());
}

#[test]
fn upsert_terms_commits_atomically_and_rolls_back_on_validation_error() {
    let folder = Folder::new();
    let store = DictionaryFile::open(&folder.join("dictionary.db")).unwrap();

    store.upsert_terms(&[]).unwrap();
    assert!(store.list_terms().unwrap().is_empty());

    let valid = Term::new(TermId::new("b-1"), "VoiceDeck", TermKind::Word, lang("en"))
        .unwrap()
        .with_aliases(["say so", "赛索"]);
    let mut invalid = Term::new(TermId::new("b-2"), "Valid", TermKind::Word, None).unwrap();
    invalid.canonical = "   ".to_owned();

    assert_eq!(
        store
            .upsert_terms(&[valid.clone(), invalid])
            .unwrap_err()
            .kind,
        ErrorKind::Validation
    );
    assert!(store.list_terms().unwrap().is_empty());

    let second = Term::new(TermId::new("b-2"), "张伟", TermKind::Word, lang("zh-Hans"))
        .unwrap()
        .with_source(TermSource::Learned);
    store
        .upsert_terms(&[valid.clone(), second.clone()])
        .unwrap();
    assert_eq!(store.list_terms().unwrap(), vec![second, valid]);
}
