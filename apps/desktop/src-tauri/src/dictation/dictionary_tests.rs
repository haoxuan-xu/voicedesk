use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use dictation_api::{DictionaryStore, LearningStore};
use dictation_types::{
    ErrorKind, LearningObservation, LearningSource, LearningStatus, Term, TermId, TermKind,
    TermSource,
};
use runtime::RuntimeConfig;
use storage::{DictionaryFile, LearningFile};

use super::*;
use crate::dictation::learning::{accept_candidate, clear_all_learning, reject_candidate};

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "voicedeck-dictionary-{label}-{}-{}",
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

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn migrate_legacy_json_imports_order_sources_dedups_and_never_reimports_after_clear() {
    let dir = TempDir::new("migrate");
    let db_path = dir.join("dictionary.db");
    let legacy_path = dir.join(LEGACY_DICTIONARY_FILE);
    fs::write(
        &legacy_path,
        r#"{
            "words": [
                { "text": "  VoiceDeck  ", "source": "manual" },
                { "text": "PostgreSQL", "source": "learned" },
                { "text": "voicedeck", "source": "learned" },
                { "text": "   ", "source": "manual" },
                "not-an-object",
                { "text": "张伟", "source": "unknown" }
            ]
        }"#,
    )
    .unwrap();

    let store = DictionaryFile::open(&db_path).unwrap();
    let expected = [
        ("VoiceDeck", "manual"),
        ("PostgreSQL", "learned"),
        ("张伟", "manual"),
    ];
    let count = migrate_legacy_json(&store, &legacy_path).unwrap();
    assert_eq!(count, expected.len());

    let listed = list_words(&store).unwrap();
    let pairs: Vec<(&str, &str)> = listed
        .iter()
        .map(|entry| (entry.text.as_str(), entry.source))
        .collect();
    assert_eq!(pairs, expected);

    clear_words(&store).unwrap();
    assert!(list_words(&store).unwrap().is_empty());
    let reopened = DictionaryFile::open(&db_path).unwrap();
    assert_eq!(migrate_legacy_json(&reopened, &legacy_path).unwrap(), 0);
    assert!(list_words(&reopened).unwrap().is_empty());
}

#[test]
fn migrate_legacy_json_handles_missing_and_corrupted_files() {
    let dir = TempDir::new("missing-corrupt");
    let store = DictionaryFile::open(&dir.join("missing.db")).unwrap();
    assert_eq!(
        migrate_legacy_json(&store, &dir.join("absent.json")).unwrap(),
        0
    );
    assert!(list_words(&store).unwrap().is_empty());

    let corrupt_path = dir.join("corrupt.json");
    fs::write(&corrupt_path, "{ not valid json").unwrap();
    let store2 = DictionaryFile::open(&dir.join("corrupt.db")).unwrap();
    let err = migrate_legacy_json(&store2, &corrupt_path).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Storage);

    fs::write(
        &corrupt_path,
        r#"{ "words": [{ "text": "Recovered", "source": "manual" }] }"#,
    )
    .unwrap();
    assert_eq!(migrate_legacy_json(&store2, &corrupt_path).unwrap(), 1);
    assert_eq!(list_words(&store2).unwrap()[0].text, "Recovered");
}

#[test]
fn add_update_delete_and_clear_enforce_validation_dedup_and_preserve_source() {
    let dir = TempDir::new("crud");
    let store = DictionaryFile::open(&dir.join("dictionary.db")).unwrap();

    assert_eq!(
        add_word(&store, "   ", &[]).unwrap_err().kind,
        ErrorKind::Validation
    );

    let added = add_word(
        &store,
        " VoiceDeck ",
        &[
            " say so ".to_owned(),
            "SAY SO".to_owned(),
            "赛索".to_owned(),
            "voicedeck".to_owned(),
            "".to_owned(),
        ],
    )
    .unwrap();
    assert_eq!(added.text, "VoiceDeck");
    assert_eq!(added.aliases, ["say so", "赛索"]);
    assert_eq!(added.source, "manual");

    assert_eq!(
        add_word(&store, "VOICEDECK", &[]).unwrap_err().kind,
        ErrorKind::AlreadyExists
    );

    let learned = Term::new(TermId::new("learned-1"), "postgres", TermKind::Word, None)
        .unwrap()
        .with_source(TermSource::Learned);
    store.upsert_term(learned).unwrap();

    let edited = update_word(
        &store,
        "learned-1",
        "PostgreSQL",
        &["postgres".to_owned(), "波斯特".to_owned()],
    )
    .unwrap();
    assert_eq!(edited.id, "learned-1");
    assert_eq!(edited.text, "PostgreSQL");
    assert_eq!(edited.aliases, ["postgres", "波斯特"]);
    assert_eq!(edited.source, "learned");

    assert_eq!(
        update_word(&store, "learned-1", "voicedeck", &[])
            .unwrap_err()
            .kind,
        ErrorKind::AlreadyExists
    );
    assert_eq!(
        update_word(&store, "missing", "Other", &[])
            .unwrap_err()
            .kind,
        ErrorKind::NotFound
    );

    let listed = list_words(&store).unwrap();
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].id, "learned-1");
    assert_eq!(listed[1].id, added.id);

    assert_eq!(
        delete_words(&store, &[added.id.clone(), "missing".to_owned()]).unwrap(),
        1
    );
    assert_eq!(list_words(&store).unwrap().len(), 1);

    clear_words(&store).unwrap();
    assert!(list_words(&store).unwrap().is_empty());
}

#[test]
fn reapply_if_saved_runs_only_when_settings_exist() {
    let mut called = 0usize;
    assert!(!reapply_if_saved(None, |_| {
        called += 1;
        Ok(())
    }));
    assert_eq!(called, 0);

    let product =
        configuration::ProductConfig::from_json(include_str!("../../../../../product.conf.json"))
            .unwrap();
    let app_initial = crate::app_config().initial_settings;
    let saved =
        SavedDictation::for_new_user(&product, &app_initial, vec!["en".to_owned()]).unwrap();
    assert!(reapply_if_saved(Some(&saved), |_| {
        called += 1;
        Ok(())
    }));
    assert_eq!(called, 1);
}

#[test]
fn dictionary_write_command_returns_ok_when_reapply_fails_and_skips_reapply_on_write_error() {
    let dir = TempDir::new("reapply-fail");
    let store = Arc::new(DictionaryFile::open(&dir.join("dictionary.db")).unwrap());
    let product =
        configuration::ProductConfig::from_json(include_str!("../../../../../product.conf.json"))
            .unwrap();
    let app_initial = crate::app_config().initial_settings;
    let saved =
        SavedDictation::for_new_user(&product, &app_initial, vec!["en".to_owned()]).unwrap();

    let writer = Arc::clone(&store);
    let mut apply_calls = 0usize;
    let added = tauri::async_runtime::block_on(run_write_and_reapply(
        move || add_word(&*writer, "VoiceDeck", &["say so".to_owned()]),
        |_| true,
        || {
            reapply_if_saved(Some(&saved), |_| {
                apply_calls += 1;
                Err(AppError::validation("broken saved settings"))
            });
        },
    ))
    .expect("committed dictionary write must succeed even when reapply fails");
    assert_eq!(apply_calls, 1);
    assert_eq!(list_words(&*store).unwrap(), vec![added]);

    let writer = Arc::clone(&store);
    let mut skipped_calls = 0usize;
    let err = tauri::async_runtime::block_on(run_write_and_reapply(
        move || add_word(&*writer, "   ", &[]),
        |_| true,
        || {
            skipped_calls += 1;
        },
    ))
    .expect_err("invalid write must surface Problem");
    assert_eq!(
        serde_json::to_value(&err).unwrap()["reason"],
        serde_json::json!("validation")
    );
    assert_eq!(skipped_calls, 0);

    let writer = Arc::clone(&store);
    let mut noop_calls = 0usize;
    let removed = tauri::async_runtime::block_on(run_write_and_reapply(
        move || delete_words(&*writer, &["missing".to_owned()]),
        |count| *count > 0,
        || {
            noop_calls += 1;
        },
    ))
    .unwrap();
    assert_eq!(removed, 0);
    assert_eq!(noop_calls, 0);
}

#[test]
fn renaming_manual_term_clears_old_accepted_learning_records_while_case_only_edit_keeps_them() {
    let dir = TempDir::new("rename-sync-learning");
    let dictionary = DictionaryFile::open(&dir.join("dictionary.db")).unwrap();
    let learning = LearningFile::open(&dir.join("learning.db")).unwrap();
    let config = RuntimeConfig::bundled().unwrap().learning;

    let observe = |misheard: &str, canonical: &str, at_ms: u64| LearningObservation {
        misheard: misheard.to_owned(),
        canonical: canonical.to_owned(),
        language: None,
        source: LearningSource::HistoryEdit,
        weight: config.history_edit_weight,
        min_occurrences: config.min_occurrences,
        min_distinct_days: config.history_edit_min_distinct_days,
        observed_at_ms: at_ms,
        history_id: None,
    };

    let manual = add_word(&dictionary, "Kubernetes", &[]).unwrap();
    let accepted_cand = learning
        .record_observation(observe("kubernetis", "Kubernetes", 1))
        .unwrap();
    accept_candidate(&learning, &dictionary, accepted_cand.id.as_str()).unwrap();
    let rejected_cand = learning
        .record_observation(observe("kube net", "Kubernetes", 1))
        .unwrap();
    reject_candidate(&learning, rejected_cand.id.as_str()).unwrap();
    assert_eq!(
        learning.list(Some(LearningStatus::Accepted)).unwrap().len(),
        1
    );

    update_word_syncing_learning(
        &dictionary,
        Some(&learning),
        &manual.id,
        "kubernetes",
        &["kubernetis".to_owned()],
    )
    .unwrap();
    assert_eq!(
        learning.list(Some(LearningStatus::Accepted)).unwrap().len(),
        1
    );

    update_word_syncing_learning(
        &dictionary,
        Some(&learning),
        &manual.id,
        "K8sPlatform",
        &["kubernetis".to_owned()],
    )
    .unwrap();
    assert!(
        learning
            .list(Some(LearningStatus::Accepted))
            .unwrap()
            .is_empty(),
        "renaming a term must remove Accepted learning records for its old canonical spelling"
    );
    assert_eq!(
        learning.list(Some(LearningStatus::Rejected)).unwrap().len(),
        1
    );

    let recreated = add_word(&dictionary, "Kubernetes", &["kubernetis".to_owned()]).unwrap();
    clear_all_learning(&learning, &dictionary).unwrap();
    let kept = dictionary
        .get_term(&TermId::new(&recreated.id))
        .unwrap()
        .unwrap();
    assert_eq!(kept.aliases, vec!["kubernetis"]);
}

#[test]
fn duplicate_term_errors_never_leak_dictionary_word_text() {
    let dir = TempDir::new("dict-privacy");
    let dictionary = DictionaryFile::open(&dir.0.join("dictionary.db")).unwrap();
    let secret_word = "CONFIDENTIAL_TERM_8842";
    let other_word = "ANOTHER_CONFIDENTIAL_TERM_9931";

    let first = add_word(&dictionary, secret_word, &[]).unwrap();
    let _second = add_word(&dictionary, other_word, &[]).unwrap();

    let add_err = add_word(&dictionary, secret_word, &[]).unwrap_err();
    assert_eq!(add_err.kind, ErrorKind::AlreadyExists);
    assert!(
        !add_err.message.contains(secret_word),
        "duplicate add error leaked dictionary term text: {}",
        add_err.message
    );

    let update_err = update_word(&dictionary, &first.id, other_word, &[]).unwrap_err();
    assert_eq!(update_err.kind, ErrorKind::AlreadyExists);
    assert!(
        !update_err.message.contains(other_word),
        "duplicate update error leaked dictionary term text: {}",
        update_err.message
    );
}
