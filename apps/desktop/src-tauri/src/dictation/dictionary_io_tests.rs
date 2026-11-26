use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use dictation_api::DictionaryStore;
use dictation_types::{Language, Term, TermId, TermKind, TermSource};
use storage::DictionaryFile;

use super::super::dictionary_format::parse_csv;
use super::*;

struct TempFolder(PathBuf);

impl TempFolder {
    fn new(label: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "voicedeck-dict-io-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempFolder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn lang(tag: &str) -> Language {
    Language::parse(tag).unwrap()
}

#[test]
fn duplicate_merge_protects_manual_terms_merges_aliases_and_fills_only_missing_language() {
    let folder = TempFolder::new("merge");
    let store = DictionaryFile::open(&folder.join("dictionary.db")).unwrap();

    let manual = Term::new(TermId::new("m-1"), "VoiceDeck", TermKind::Word, lang("en"))
        .unwrap()
        .with_aliases(["say so"])
        .with_source(TermSource::Manual);
    let manual_no_lang = Term::new(TermId::new("m-2"), "张伟", TermKind::Word, None)
        .unwrap()
        .with_aliases(["章伟"])
        .with_source(TermSource::Manual);
    let learned = Term::new(TermId::new("l-1"), "PostgreSQL", TermKind::Word, None)
        .unwrap()
        .with_aliases(["postgres"])
        .with_source(TermSource::Learned);
    store
        .upsert_terms(&[manual, manual_no_lang, learned])
        .unwrap();

    let csv = concat!(
        "canonical,aliases,language,source\n",
        "voicedeck,SAY SO|赛索,zh-Hans,learned\n",
        "张伟,章伟,zh-Hans,manual\n",
        "postgresql,波斯特,en,manual\n",
        "VoiceDeck,say so,en,manual\n",
        "Kubernetes,k8s,en,manual\n",
        "kubernetes,酷伯|K8S,zh-Hans,learned\n",
    );
    let parsed = parse_csv(csv);
    assert!(parsed.errors.is_empty());

    let existing = store.list_terms().unwrap();
    let plan = plan_import(&parsed.terms, &existing).unwrap();
    assert_eq!(plan.new_count, 1);
    assert_eq!(plan.duplicate_count, parsed.terms.len() - 1);
    assert_eq!(plan.merged_count, existing.len());

    let outcome = commit_import(&store, &parsed.terms).unwrap();
    assert_eq!(outcome.added_count, 1);
    assert_eq!(outcome.merged_count, existing.len());
    assert_eq!(outcome.duplicate_count, plan.duplicate_count);

    let after = store.list_terms().unwrap();
    let by_canonical = |name: &str| {
        after
            .iter()
            .find(|term| term.canonical == name)
            .unwrap_or_else(|| panic!("missing term {name}"))
    };

    let voicedeck = by_canonical("VoiceDeck");
    assert_eq!(voicedeck.source, TermSource::Manual);
    assert_eq!(voicedeck.language, Some(lang("en")));
    assert_eq!(voicedeck.aliases, ["say so", "赛索"]);

    let zhang = by_canonical("张伟");
    assert_eq!(zhang.source, TermSource::Manual);
    assert_eq!(zhang.language, Some(lang("zh-Hans")));
    assert_eq!(zhang.aliases, ["章伟"]);

    let pg = by_canonical("PostgreSQL");
    assert_eq!(pg.source, TermSource::Learned);
    assert_eq!(pg.language, Some(lang("en")));
    assert_eq!(pg.aliases, ["postgres", "波斯特"]);

    let k8s = by_canonical("Kubernetes");
    assert_eq!(k8s.source, TermSource::Manual);
    assert_eq!(k8s.language, Some(lang("en")));
    assert_eq!(k8s.aliases, ["k8s", "酷伯"]);
}

#[test]
fn commit_replans_against_live_database_so_terms_added_after_preview_are_not_overwritten() {
    let folder = TempFolder::new("live-replan");
    let store = DictionaryFile::open(&folder.join("dictionary.db")).unwrap();
    let file = folder.join("words.csv");
    fs::write(&file, "voicedeck,赛索,zh-Hans\n").unwrap();

    let (pick, pending) = prepare_import_from_path(
        &file,
        &store.list_terms().unwrap(),
        crate::app_config().dictionary.max_import_bytes,
        crate::app_config().dictionary.max_preview_errors,
    )
    .unwrap();
    let DictionaryImportPickResult::Ready { preview } = pick else {
        panic!("expected Ready preview");
    };
    assert_eq!(preview.new_count, 1);
    assert_eq!(preview.duplicate_count, 0);
    assert_eq!(
        preview.first_entry,
        Some(ImportPreviewEntry {
            line: 1,
            canonical: "voicedeck".to_owned(),
            aliases: vec!["赛索".to_owned()],
            language: Some("zh-Hans".to_owned()),
        })
    );

    let manual = Term::new(
        TermId::new("late-1"),
        "VoiceDeck",
        TermKind::Word,
        lang("en"),
    )
    .unwrap()
    .with_aliases(["say so"])
    .with_source(TermSource::Manual);
    store.upsert_term(manual).unwrap();

    let outcome = commit_import(&store, &pending.unwrap().terms).unwrap();
    assert_eq!(outcome.added_count, 0);
    assert_eq!(outcome.merged_count, 1);
    assert_eq!(outcome.duplicate_count, 1);

    let saved = store.list_terms().unwrap();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].canonical, "VoiceDeck");
    assert_eq!(saved[0].language, Some(lang("en")));
    assert_eq!(saved[0].aliases, ["say so", "赛索"]);
    assert_eq!(saved[0].source, TermSource::Manual);
}

#[test]
fn prepare_import_from_path_enforces_format_size_encoding_and_error_preview_cap() {
    let folder = TempFolder::new("limits");

    let json_path = folder.join("words.json");
    fs::write(&json_path, "{}").unwrap();
    let (res, pending) = prepare_import_from_path(&json_path, &[], 1, 1).unwrap();
    assert_eq!(
        res,
        DictionaryImportPickResult::Rejected {
            reason: ImportFileRejectReason::UnsupportedFormat,
        }
    );
    assert!(pending.is_none());

    let big_path = folder.join("big.txt");
    fs::write(&big_path, "VoiceDeck").unwrap();
    let (res, pending) = prepare_import_from_path(&big_path, &[], 2, 1).unwrap();
    assert_eq!(
        res,
        DictionaryImportPickResult::Rejected {
            reason: ImportFileRejectReason::FileTooLarge,
        }
    );
    assert!(pending.is_none());

    let gbk_path = folder.join("gbk.txt");
    fs::write(&gbk_path, b"\xc4\xe3\xba\xc3").unwrap();
    let (res, pending) = prepare_import_from_path(
        &gbk_path,
        &[],
        crate::app_config().dictionary.max_import_bytes,
        crate::app_config().dictionary.max_preview_errors,
    )
    .unwrap();
    assert_eq!(
        res,
        DictionaryImportPickResult::Rejected {
            reason: ImportFileRejectReason::InvalidEncoding,
        }
    );
    assert!(pending.is_none());

    let errors_path = folder.join("errors.csv");
    fs::write(&errors_path, ",a\n,b\n,c\n").unwrap();
    let (res, pending) = prepare_import_from_path(
        &errors_path,
        &[],
        crate::app_config().dictionary.max_import_bytes,
        1,
    )
    .unwrap();
    let DictionaryImportPickResult::Ready { preview } = res else {
        panic!("expected Ready preview");
    };
    assert_eq!(preview.file_name, "errors.csv");
    assert_eq!(preview.error_count, preview.total_rows);
    assert_eq!(preview.errors.len(), 1);
    assert_eq!(preview.errors[0].line, 1);
    assert!(pending.is_some());
}

#[test]
fn csv_and_txt_export_round_trip_identically_across_chinese_english_and_mixed_terms() {
    let folder = TempFolder::new("roundtrip");
    let store = DictionaryFile::open(&folder.join("dictionary.db")).unwrap();

    let seed = [
        Term::new(TermId::new("t-1"), "VoiceDeck", TermKind::Word, lang("en"))
            .unwrap()
            .with_aliases(["say so", "赛索", "賽索"])
            .with_source(TermSource::Manual),
        Term::new(TermId::new("t-2"), "张伟", TermKind::Word, lang("zh-Hans"))
            .unwrap()
            .with_aliases(["章伟", "张玮"])
            .with_source(TermSource::Learned),
        Term::new(
            TermId::new("t-3"),
            "Qwen3-ASR 語音模型",
            TermKind::Word,
            lang("zh-Hant-TW"),
        )
        .unwrap()
        .with_aliases(["千問語音", "qwen asr"])
        .with_source(TermSource::Manual),
        Term::new(
            TermId::new("t-4"),
            "Foo, \"Bar\" Inc.",
            TermKind::Word,
            None,
        )
        .unwrap()
        .with_aliases(["foo, bar", "Foo \"Bar\""])
        .with_source(TermSource::Learned),
    ];
    store.upsert_terms(&seed).unwrap();

    let csv_before = format_export(DictionaryFileFormat::Csv, &store.list_terms().unwrap());
    let csv_path = folder.join("export.csv");
    write_export_file(&csv_path, &csv_before).unwrap();

    let (same_pick, _) = prepare_import_from_path(
        &csv_path,
        &store.list_terms().unwrap(),
        crate::app_config().dictionary.max_import_bytes,
        crate::app_config().dictionary.max_preview_errors,
    )
    .unwrap();
    let DictionaryImportPickResult::Ready { preview } = same_pick else {
        panic!("expected Ready");
    };
    assert_eq!(preview.new_count, 0);
    assert_eq!(preview.merged_count, 0);
    assert_eq!(preview.error_count, 0);
    assert_eq!(preview.duplicate_count, seed.len());

    store.clear_terms().unwrap();
    let (reimport_pick, pending) = prepare_import_from_path(
        &csv_path,
        &store.list_terms().unwrap(),
        crate::app_config().dictionary.max_import_bytes,
        crate::app_config().dictionary.max_preview_errors,
    )
    .unwrap();
    let DictionaryImportPickResult::Ready { preview } = reimport_pick else {
        panic!("expected Ready");
    };
    assert_eq!(preview.new_count, seed.len());
    assert_eq!(preview.duplicate_count, 0);
    assert_eq!(preview.error_count, 0);
    assert_eq!(preview.first_entry.as_ref().map(|e| e.line), Some(2));
    commit_import(&store, &pending.unwrap().terms).unwrap();

    let csv_after = format_export(DictionaryFileFormat::Csv, &store.list_terms().unwrap());
    assert_eq!(csv_after, csv_before);

    let txt_before = format_export(DictionaryFileFormat::Txt, &store.list_terms().unwrap());
    let txt_path = folder.join("export.txt");
    write_export_file(&txt_path, &txt_before).unwrap();

    let (txt_same_pick, txt_same_pending) = prepare_import_from_path(
        &txt_path,
        &store.list_terms().unwrap(),
        crate::app_config().dictionary.max_import_bytes,
        crate::app_config().dictionary.max_preview_errors,
    )
    .unwrap();
    let DictionaryImportPickResult::Ready { preview } = txt_same_pick else {
        panic!("expected Ready");
    };
    assert_eq!(preview.new_count, 0);
    assert_eq!(preview.merged_count, 0);
    assert_eq!(preview.duplicate_count, seed.len());
    commit_import(&store, &txt_same_pending.unwrap().terms).unwrap();
    assert_eq!(
        format_export(DictionaryFileFormat::Csv, &store.list_terms().unwrap()),
        csv_before
    );

    store.clear_terms().unwrap();
    let (_, txt_pending) = prepare_import_from_path(
        &txt_path,
        &store.list_terms().unwrap(),
        crate::app_config().dictionary.max_import_bytes,
        crate::app_config().dictionary.max_preview_errors,
    )
    .unwrap();
    commit_import(&store, &txt_pending.unwrap().terms).unwrap();
    let txt_after = format_export(DictionaryFileFormat::Txt, &store.list_terms().unwrap());
    assert_eq!(txt_after, txt_before);
}

#[test]
fn confirm_and_cancel_enforce_pending_import_tokens_and_prevent_replay() {
    let folder = TempFolder::new("token-flow");
    let store = DictionaryFile::open(&folder.join("dictionary.db")).unwrap();
    let slot = std::sync::Mutex::new(None);
    let limits = crate::app_config().dictionary;

    assert_eq!(
        take_pending_import(&slot, "missing-token")
            .unwrap_err()
            .kind,
        dictation_types::ErrorKind::NotFound
    );
    cancel_pending_import(&slot, "missing-token");

    let first_file = folder.join("first.csv");
    fs::write(&first_file, "VoiceDeck,赛索,en\n").unwrap();
    let (pick, pending) = prepare_import_from_path(
        &first_file,
        &store.list_terms().unwrap(),
        limits.max_import_bytes,
        limits.max_preview_errors,
    )
    .unwrap();
    let DictionaryImportPickResult::Ready { preview } = pick else {
        panic!("expected Ready preview");
    };
    let first_token = preview.token.clone();
    stage_pending_import(&slot, pending);

    assert_eq!(
        take_pending_import(&slot, "wrong-token").unwrap_err().kind,
        dictation_types::ErrorKind::NotFound
    );
    cancel_pending_import(&slot, "wrong-token");
    assert!(
        store.list_terms().unwrap().is_empty(),
        "rejected confirm must not write to the dictionary"
    );

    let taken = take_pending_import(&slot, &first_token).expect("matching token succeeds");
    let outcome = commit_import(&store, &taken.terms).unwrap();
    assert_eq!(outcome.added_count, 1);
    assert_eq!(store.list_terms().unwrap().len(), 1);
    assert_eq!(
        take_pending_import(&slot, &first_token).unwrap_err().kind,
        dictation_types::ErrorKind::NotFound
    );

    let second_file = folder.join("second.csv");
    fs::write(&second_file, "Kubernetes,k8s,en\n").unwrap();
    let (pick, pending) = prepare_import_from_path(
        &second_file,
        &store.list_terms().unwrap(),
        limits.max_import_bytes,
        limits.max_preview_errors,
    )
    .unwrap();
    let DictionaryImportPickResult::Ready { preview } = pick else {
        panic!("expected Ready preview");
    };
    let second_token = preview.token;
    stage_pending_import(&slot, pending);

    cancel_pending_import(&slot, &second_token);
    assert_eq!(
        take_pending_import(&slot, &second_token).unwrap_err().kind,
        dictation_types::ErrorKind::NotFound
    );
    assert_eq!(store.list_terms().unwrap().len(), 1);

    let third_file = folder.join("third.csv");
    fs::write(&third_file, "PostgreSQL,postgres,en\n").unwrap();
    let (pick_old, pending_old) = prepare_import_from_path(
        &second_file,
        &store.list_terms().unwrap(),
        limits.max_import_bytes,
        limits.max_preview_errors,
    )
    .unwrap();
    let DictionaryImportPickResult::Ready {
        preview: old_preview,
    } = pick_old
    else {
        panic!("expected Ready preview");
    };
    let (pick_new, pending_new) = prepare_import_from_path(
        &third_file,
        &store.list_terms().unwrap(),
        limits.max_import_bytes,
        limits.max_preview_errors,
    )
    .unwrap();
    let DictionaryImportPickResult::Ready {
        preview: new_preview,
    } = pick_new
    else {
        panic!("expected Ready preview");
    };
    stage_pending_import(&slot, pending_old);
    stage_pending_import(&slot, pending_new);

    assert_eq!(
        take_pending_import(&slot, &old_preview.token)
            .unwrap_err()
            .kind,
        dictation_types::ErrorKind::NotFound
    );
    let newest = take_pending_import(&slot, &new_preview.token).expect("newest token succeeds");
    commit_import(&store, &newest.terms).unwrap();
    let terms = store.list_terms().unwrap();
    assert!(terms.iter().any(|t| t.canonical == "PostgreSQL"));
    assert!(!terms.iter().any(|t| t.canonical == "Kubernetes"));
}

#[test]
fn export_dictionary_to_restores_deleted_csv_and_txt_extensions() {
    let folder = TempFolder::new("export-ext");
    let csv = "word,aliases,language,source\nVoiceDeck,say so,en,manual\n";
    let csv_written =
        export_dictionary_to(DictionaryFileFormat::Csv, csv, folder.join("my-dict")).unwrap();
    assert_eq!(csv_written, folder.join("my-dict.csv"));
    assert!(!folder.join("my-dict").exists());
    assert_eq!(fs::read_to_string(&csv_written).unwrap(), csv);

    let dotted_csv =
        export_dictionary_to(DictionaryFileFormat::Csv, csv, folder.join("dict.v2")).unwrap();
    assert_eq!(dotted_csv, folder.join("dict.v2.csv"));
    assert_eq!(fs::read_to_string(&dotted_csv).unwrap(), csv);

    let txt = "VoiceDeck\n";
    let txt_written =
        export_dictionary_to(DictionaryFileFormat::Txt, txt, folder.join("words-only")).unwrap();
    assert_eq!(txt_written, folder.join("words-only.txt"));
    assert!(!folder.join("words-only").exists());
    assert_eq!(fs::read_to_string(&txt_written).unwrap(), txt);
}
