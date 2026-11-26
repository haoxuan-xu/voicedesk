use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use dictation_api::{DictionaryStore, HistoryStore, LearningStore};
use dictation_types::{
    ErrorKind, HistoryEntry, HistoryId, Languages, LearningObservation, LearningSource,
    LearningStatus, ModeId, Term, TermId, TermKind, TermSource, Transcript, TranscriptId,
};
use runtime::RuntimeConfig;
use storage::{DictionaryFile, HistoryFile, LearningFile};

use super::*;
use crate::dictation::dictionary::delete_words_syncing_learning;
use crate::dictation::history::edit_entry_text;

struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "desktop-learning-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::remove_dir_all(&path);
        Self(path)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn history_edit_obs(
    misheard: &str,
    canonical: &str,
    observed_at_ms: u64,
    config: &LearningConfig,
) -> LearningObservation {
    LearningObservation {
        misheard: misheard.to_owned(),
        canonical: canonical.to_owned(),
        language: None,
        source: LearningSource::HistoryEdit,
        weight: config.history_edit_weight,
        min_occurrences: config.min_occurrences,
        min_distinct_days: config.history_edit_min_distinct_days,
        observed_at_ms,
        history_id: None,
    }
}

#[test]
fn accept_promotes_to_learned_term_merges_aliases_and_reject_blocks_reproposal() {
    let folder = Folder::new();
    let learning = LearningFile::open(&folder.0.join("learning.db")).unwrap();
    let dictionary = DictionaryFile::open(&folder.0.join("dictionary.db")).unwrap();
    let config = RuntimeConfig::bundled().unwrap().learning;

    let cand = learning
        .record_observation(LearningObservation {
            misheard: "赛搜".to_owned(),
            canonical: "VoiceDeck".to_owned(),
            language: None,
            source: LearningSource::HistoryEdit,
            weight: config.history_edit_weight,
            min_occurrences: config.min_occurrences,
            min_distinct_days: config.history_edit_min_distinct_days,
            observed_at_ms: 1,
            history_id: Some(HistoryId::new("h-1")),
        })
        .unwrap();
    assert_eq!(cand.status, LearningStatus::Pending);

    let word = accept_candidate(&learning, &dictionary, cand.id.as_str()).unwrap();
    assert_eq!(word.text, "VoiceDeck");
    assert_eq!(word.aliases, vec!["赛搜"]);
    assert_eq!(word.source, "learned");
    assert_eq!(
        learning.get(&cand.id).unwrap().unwrap().status,
        LearningStatus::Accepted
    );

    let second = learning
        .record_observation(LearningObservation {
            misheard: "say so".to_owned(),
            canonical: "VoiceDeck".to_owned(),
            language: None,
            source: LearningSource::HistoryEdit,
            weight: config.history_edit_weight,
            min_occurrences: config.min_occurrences,
            min_distinct_days: config.history_edit_min_distinct_days,
            observed_at_ms: 2,
            history_id: Some(HistoryId::new("h-2")),
        })
        .unwrap();
    let merged = accept_candidate(&learning, &dictionary, second.id.as_str()).unwrap();
    assert_eq!(merged.id, word.id);
    assert_eq!(merged.aliases, vec!["赛搜", "say so"]);
    assert_eq!(dictionary.list_terms().unwrap().len(), 1);

    let manual = Term::new(TermId::new("manual-1"), "Kubernetes", TermKind::Word, None)
        .unwrap()
        .with_source(TermSource::Manual);
    dictionary.upsert_term(manual).unwrap();
    let kube = learning
        .record_observation(LearningObservation {
            misheard: "kubernetis".to_owned(),
            canonical: "Kubernetes".to_owned(),
            language: None,
            source: LearningSource::HistoryEdit,
            weight: config.history_edit_weight,
            min_occurrences: config.min_occurrences,
            min_distinct_days: config.history_edit_min_distinct_days,
            observed_at_ms: 2,
            history_id: None,
        })
        .unwrap();
    let kept_manual = accept_candidate(&learning, &dictionary, kube.id.as_str()).unwrap();
    assert_eq!(kept_manual.source, "manual");
    assert_eq!(kept_manual.aliases, vec!["kubernetis"]);

    let unwanted = learning
        .record_observation(LearningObservation {
            misheard: "foo bar".to_owned(),
            canonical: "FooBar".to_owned(),
            language: None,
            source: LearningSource::HistoryEdit,
            weight: config.history_edit_weight,
            min_occurrences: config.min_occurrences,
            min_distinct_days: config.history_edit_min_distinct_days,
            observed_at_ms: 2,
            history_id: None,
        })
        .unwrap();
    reject_candidate(&learning, unwanted.id.as_str()).unwrap();
    assert!(
        list_state(&learning, &config, 2)
            .unwrap()
            .pending
            .is_empty()
    );

    let reobserved = learning
        .record_observation(LearningObservation {
            misheard: "FOO BAR".to_owned(),
            canonical: "FooBar".to_owned(),
            language: None,
            source: LearningSource::HistoryEdit,
            weight: config.history_edit_weight,
            min_occurrences: config.min_occurrences,
            min_distinct_days: config.history_edit_min_distinct_days,
            observed_at_ms: 2,
            history_id: None,
        })
        .unwrap();
    assert_eq!(reobserved.status, LearningStatus::Rejected);

    delete_words_syncing_learning(&dictionary, Some(&learning), std::slice::from_ref(&word.id))
        .unwrap();
    assert_eq!(
        learning.list(Some(LearningStatus::Rejected)).unwrap().len(),
        1
    );
    assert_eq!(
        learning
            .list(Some(LearningStatus::Accepted))
            .unwrap()
            .into_iter()
            .filter(|c| c.canonical == "VoiceDeck")
            .count(),
        0
    );

    assert_eq!(
        accept_candidate(&learning, &dictionary, "missing")
            .unwrap_err()
            .kind,
        ErrorKind::NotFound
    );
    assert_eq!(
        reject_candidate(&learning, "missing").unwrap_err().kind,
        ErrorKind::NotFound
    );
}

#[test]
fn clear_all_learning_preserves_manual_terms_and_history_edit_triggers_signal_b() {
    let folder = Folder::new();
    let history = HistoryFile::open(&folder.0.join("history.db")).unwrap();
    let learning = LearningFile::open(&folder.0.join("learning.db")).unwrap();
    let dictionary = DictionaryFile::open(&folder.0.join("dictionary.db")).unwrap();
    let config = RuntimeConfig::bundled().unwrap().learning;

    let mut transcript = Transcript::new(
        TranscriptId::new("t-1"),
        "请打开赛搜开始今天的语音记录",
        Languages::parse("zh+en").unwrap(),
    );
    transcript.final_text = Some("请打开赛搜开始今天的语音记录".to_owned());
    history
        .append(HistoryEntry::new(
            HistoryId::new("h-1"),
            transcript,
            ModeId::new("dictation"),
            1,
        ))
        .unwrap();

    let edited_off = edit_entry_text(
        &history,
        Some(&learning),
        Some(&dictionary),
        &config,
        false,
        "h-1",
        "请打开酷波开始今天的语音记录",
        1,
    )
    .unwrap();
    assert_eq!(edited_off.text, "请打开酷波开始今天的语音记录");
    assert_eq!(learning.count_all().unwrap(), 0);

    let edited_on = edit_entry_text(
        &history,
        Some(&learning),
        Some(&dictionary),
        &config,
        true,
        "h-1",
        "请打开 VoiceDeck 开始今天的语音记录",
        2,
    )
    .unwrap();
    assert_eq!(edited_on.text, "请打开 VoiceDeck 开始今天的语音记录");
    let state = list_state(&learning, &config, 2).unwrap();
    assert_eq!(state.pending.len(), 1);
    assert_eq!(state.pending[0].misheard, "酷波");
    assert_eq!(state.pending[0].canonical, "VoiceDeck");
    assert_eq!(state.pending[0].source, "history-edit");
    assert_eq!(state.pending[0].history_id.as_deref(), Some("h-1"));

    accept_candidate(&learning, &dictionary, &state.pending[0].id).unwrap();
    dictionary
        .upsert_term(
            Term::new(TermId::new("m-1"), "OpenSource", TermKind::Word, None)
                .unwrap()
                .with_source(TermSource::Manual),
        )
        .unwrap();

    let removed = clear_all_learning(&learning, &dictionary).unwrap();
    assert_eq!(removed, 1);
    assert_eq!(learning.count_all().unwrap(), 0);
    let remaining = dictionary.list_terms().unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].canonical, "OpenSource");
    assert_eq!(remaining[0].source, TermSource::Manual);
}

#[test]
fn editing_translation_history_preserves_original_text_and_does_not_misassign_source_language() {
    let folder = Folder::new();
    let history = HistoryFile::open(&folder.0.join("history.db")).unwrap();
    let learning = LearningFile::open(&folder.0.join("learning.db")).unwrap();
    let dictionary = DictionaryFile::open(&folder.0.join("dictionary.db")).unwrap();
    let config = RuntimeConfig::bundled().unwrap().learning;

    let mut transcript = Transcript::new(
        TranscriptId::new("t-tr"),
        "我们在用库伯内蒂斯部署服务",
        Languages::parse("zh").unwrap(),
    );
    transcript.final_text = Some("We deploy services with kubernetis.".to_owned());
    history
        .append(HistoryEntry::new(
            HistoryId::new("h-tr"),
            transcript,
            ModeId::new("translate"),
            1,
        ))
        .unwrap();

    let edited = edit_entry_text(
        &history,
        Some(&learning),
        Some(&dictionary),
        &config,
        true,
        "h-tr",
        "We deploy services with Kubernetes.",
        2,
    )
    .unwrap();
    assert_eq!(edited.kind, "translate");
    assert_eq!(edited.text, "We deploy services with Kubernetes.");
    assert_eq!(
        edited.original_text.as_deref(),
        Some("我们在用库伯内蒂斯部署服务")
    );

    let pending = list_state(&learning, &config, 2).unwrap().pending;
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].misheard, "kubernetis");
    assert_eq!(pending[0].canonical, "Kubernetes");
    assert_eq!(pending[0].language, None);
    assert_eq!(pending[0].history_id.as_deref(), Some("h-tr"));
}

#[test]
fn clear_all_learning_removes_learned_aliases_merged_into_manual_terms_and_keeps_manual_aliases() {
    let folder = Folder::new();
    let learning = LearningFile::open(&folder.0.join("learning.db")).unwrap();
    let dictionary = DictionaryFile::open(&folder.0.join("dictionary.db")).unwrap();
    let config = RuntimeConfig::bundled().unwrap().learning;

    let manual = Term::new(
        TermId::new("manual-k8s"),
        "Kubernetes",
        TermKind::Word,
        None,
    )
    .unwrap()
    .with_source(TermSource::Manual)
    .with_aliases(vec!["k8s".to_owned(), "already-manual".to_owned()]);
    dictionary.upsert_term(manual).unwrap();

    let new_alias_candidate = learning
        .record_observation(history_edit_obs("kubernetis", "Kubernetes", 1, &config))
        .unwrap();
    let accepted =
        accept_candidate(&learning, &dictionary, new_alias_candidate.id.as_str()).unwrap();
    assert_eq!(accepted.source, "manual");
    assert_eq!(
        accepted.aliases,
        vec!["k8s", "already-manual", "kubernetis"]
    );
    assert_eq!(
        learning
            .get(&new_alias_candidate.id)
            .unwrap()
            .unwrap()
            .status,
        LearningStatus::Accepted
    );

    let existing_alias_candidate = learning
        .record_observation(history_edit_obs("ALREADY-MANUAL", "Kubernetes", 2, &config))
        .unwrap();
    let unchanged =
        accept_candidate(&learning, &dictionary, existing_alias_candidate.id.as_str()).unwrap();
    assert_eq!(
        unchanged.aliases,
        vec!["k8s", "already-manual", "kubernetis"]
    );
    assert_ne!(
        learning
            .get(&existing_alias_candidate.id)
            .unwrap()
            .unwrap()
            .status,
        LearningStatus::Accepted
    );
    assert!(
        list_state(&learning, &config, 2)
            .unwrap()
            .pending
            .is_empty()
    );

    let changed = clear_all_learning(&learning, &dictionary).unwrap();
    assert_eq!(changed, 1);
    assert_eq!(learning.count_all().unwrap(), 0);
    let remaining = dictionary.list_terms().unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].canonical, "Kubernetes");
    assert_eq!(remaining[0].source, TermSource::Manual);
    assert_eq!(remaining[0].aliases, vec!["k8s", "already-manual"]);
}

#[test]
fn accept_candidate_refuses_merging_misheard_that_matches_another_terms_canonical() {
    let folder = Folder::new();
    let learning = LearningFile::open(&folder.0.join("learning.db")).unwrap();
    let dictionary = DictionaryFile::open(&folder.0.join("dictionary.db")).unwrap();
    let config = RuntimeConfig::bundled().unwrap().learning;

    dictionary
        .upsert_term(
            Term::new(TermId::new("manual-alice"), "Alice", TermKind::Word, None)
                .unwrap()
                .with_source(TermSource::Manual),
        )
        .unwrap();

    let cand_new = learning
        .record_observation(history_edit_obs("alice", "Alicia", 1, &config))
        .unwrap();
    let err = accept_candidate(&learning, &dictionary, cand_new.id.as_str())
        .expect_err("accepting must refuse turning another entry's canonical into an alias");
    assert_eq!(err.kind, ErrorKind::AlreadyExists);
    assert_eq!(dictionary.list_terms().unwrap().len(), 1);
    assert_eq!(
        learning.get(&cand_new.id).unwrap().unwrap().status,
        LearningStatus::Pending
    );

    dictionary
        .upsert_term(
            Term::new(TermId::new("manual-alicia"), "Alicia", TermKind::Word, None)
                .unwrap()
                .with_source(TermSource::Manual)
                .with_aliases(vec!["alisha".to_owned()]),
        )
        .unwrap();
    let err = accept_candidate(&learning, &dictionary, cand_new.id.as_str()).expect_err(
        "accepting must also refuse merging another entry's canonical onto an existing entry",
    );
    assert_eq!(err.kind, ErrorKind::AlreadyExists);
    let alicia = dictionary
        .get_term(&TermId::new("manual-alicia"))
        .unwrap()
        .unwrap();
    assert_eq!(alicia.aliases, vec!["alisha"]);
}

#[test]
fn deleting_manual_term_clears_its_accepted_learning_records_so_recreated_manual_alias_survives_clear()
 {
    let folder = Folder::new();
    let learning = LearningFile::open(&folder.0.join("learning.db")).unwrap();
    let dictionary = DictionaryFile::open(&folder.0.join("dictionary.db")).unwrap();
    let config = RuntimeConfig::bundled().unwrap().learning;

    let manual = Term::new(TermId::new("manual-1"), "Kubernetes", TermKind::Word, None)
        .unwrap()
        .with_source(TermSource::Manual);
    dictionary.upsert_term(manual).unwrap();
    let candidate = learning
        .record_observation(history_edit_obs("kubernetis", "Kubernetes", 1, &config))
        .unwrap();
    accept_candidate(&learning, &dictionary, candidate.id.as_str()).unwrap();
    assert_eq!(
        learning.list(Some(LearningStatus::Accepted)).unwrap().len(),
        1
    );

    delete_words_syncing_learning(&dictionary, Some(&learning), &["manual-1".to_owned()]).unwrap();
    assert!(
        learning
            .list(Some(LearningStatus::Accepted))
            .unwrap()
            .is_empty(),
        "deleting a manual term must remove Accepted records for that canonical spelling"
    );

    let recreated = Term::new(TermId::new("manual-2"), "Kubernetes", TermKind::Word, None)
        .unwrap()
        .with_source(TermSource::Manual)
        .with_aliases(vec!["kubernetis".to_owned()]);
    dictionary.upsert_term(recreated).unwrap();

    clear_all_learning(&learning, &dictionary).unwrap();
    let remaining = dictionary.list_terms().unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].aliases, vec!["kubernetis"]);
}
