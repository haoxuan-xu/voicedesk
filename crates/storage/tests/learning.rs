use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use dictation_api::LearningStore;
use dictation_types::{HistoryId, Language, LearningObservation, LearningSource, LearningStatus};
use storage::LearningFile;

const DAY_MS: u64 = 86_400_000;

struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "storage-learning-test-{}-{}",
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

fn llm_observation(
    misheard: &str,
    canonical: &str,
    day: u64,
    offset_ms: u64,
    history_id: &str,
) -> LearningObservation {
    LearningObservation {
        misheard: misheard.to_owned(),
        canonical: canonical.to_owned(),
        language: Some(Language::parse("en").unwrap()),
        source: LearningSource::LlmCorrection,
        weight: 1,
        min_occurrences: 3,
        min_distinct_days: 2,
        observed_at_ms: day * DAY_MS + offset_ms,
        history_id: Some(HistoryId::new(history_id)),
    }
}

#[test]
fn observations_promote_to_pending_only_after_count_and_distinct_day_thresholds() {
    let folder = Folder::new();
    let path = folder.join("learning.db");
    let store = LearningFile::open(&path).unwrap();

    let first = store
        .record_observation(llm_observation(
            "kubernetis",
            "Kubernetes",
            10,
            1_000,
            "h-1",
        ))
        .unwrap();
    assert_eq!(first.status, LearningStatus::Observing);
    assert_eq!(first.count, 1);
    assert_eq!(first.distinct_days, 1);

    let second = store
        .record_observation(llm_observation(
            "Kubernetis",
            "Kubernetes",
            10,
            2_000,
            "h-2",
        ))
        .unwrap();
    assert_eq!(second.id, first.id);
    assert_eq!(second.status, LearningStatus::Observing);
    assert_eq!(second.count, 2);
    assert_eq!(second.distinct_days, 1);

    let third_same_day = store
        .record_observation(llm_observation(
            "kubernetis",
            "Kubernetes",
            10,
            3_000,
            "h-3",
        ))
        .unwrap();
    assert_eq!(third_same_day.status, LearningStatus::Observing);
    assert_eq!(third_same_day.count, 3);
    assert_eq!(third_same_day.distinct_days, 1);

    let next_day = store
        .record_observation(llm_observation("kubernetis", "Kubernetes", 11, 500, "h-4"))
        .unwrap();
    assert_eq!(next_day.id, first.id);
    assert_eq!(next_day.status, LearningStatus::Pending);
    assert_eq!(next_day.count, 4);
    assert_eq!(next_day.distinct_days, 2);
    assert_eq!(next_day.first_seen_ms, 10 * DAY_MS + 1_000);
    assert_eq!(next_day.last_seen_ms, 11 * DAY_MS + 500);
    assert_eq!(next_day.history_id, Some(HistoryId::new("h-4")));

    let reopened = LearningFile::open(&path).unwrap();
    assert_eq!(reopened.get(&first.id).unwrap(), Some(next_day.clone()));
    assert_eq!(
        reopened.list(Some(LearningStatus::Pending)).unwrap(),
        vec![next_day]
    );
}

#[test]
fn strong_history_edit_signal_promotes_immediately_and_upgrades_existing_source() {
    let folder = Folder::new();
    let store = LearningFile::open(&folder.join("learning.db")).unwrap();

    let initial = store
        .record_observation(llm_observation("赛搜", "VoiceDeck", 5, 1_000, "h-1"))
        .unwrap();
    assert_eq!(initial.status, LearningStatus::Observing);
    assert_eq!(initial.source, LearningSource::LlmCorrection);

    let promoted = store
        .record_observation(LearningObservation {
            misheard: "赛搜".to_owned(),
            canonical: "VoiceDeck".to_owned(),
            language: Some(Language::parse("zh").unwrap()),
            source: LearningSource::HistoryEdit,
            weight: 3,
            min_occurrences: 3,
            min_distinct_days: 1,
            observed_at_ms: 5 * DAY_MS + 5_000,
            history_id: Some(HistoryId::new("h-2")),
        })
        .unwrap();
    assert_eq!(promoted.id, initial.id);
    assert_eq!(promoted.status, LearningStatus::Pending);
    assert_eq!(promoted.source, LearningSource::HistoryEdit);
    assert_eq!(promoted.count, 4);
    assert_eq!(promoted.history_id, Some(HistoryId::new("h-2")));

    let direct = store
        .record_observation(LearningObservation {
            misheard: "テスト".to_owned(),
            canonical: "テキスト".to_owned(),
            language: Some(Language::parse("ja").unwrap()),
            source: LearningSource::HistoryEdit,
            weight: 3,
            min_occurrences: 3,
            min_distinct_days: 1,
            observed_at_ms: 6 * DAY_MS + 100,
            history_id: Some(HistoryId::new("h-3")),
        })
        .unwrap();
    assert_eq!(direct.status, LearningStatus::Pending);
    assert_eq!(direct.count, 3);
}

#[test]
fn rejected_and_accepted_pairs_are_not_reproposed() {
    let folder = Folder::new();
    let store = LearningFile::open(&folder.join("learning.db")).unwrap();

    let candidate = store
        .record_observation(LearningObservation {
            misheard: "kubernetis".to_owned(),
            canonical: "Kubernetes".to_owned(),
            language: None,
            source: LearningSource::HistoryEdit,
            weight: 3,
            min_occurrences: 3,
            min_distinct_days: 1,
            observed_at_ms: DAY_MS,
            history_id: Some(HistoryId::new("h-1")),
        })
        .unwrap();
    assert_eq!(candidate.status, LearningStatus::Pending);
    assert!(
        store
            .set_status(&candidate.id, LearningStatus::Rejected)
            .unwrap()
    );

    let after_reject = store
        .record_observation(LearningObservation {
            misheard: "KUBERNETIS".to_owned(),
            canonical: "Kubernetes".to_owned(),
            language: None,
            source: LearningSource::HistoryEdit,
            weight: 5,
            min_occurrences: 1,
            min_distinct_days: 1,
            observed_at_ms: 5 * DAY_MS,
            history_id: Some(HistoryId::new("h-2")),
        })
        .unwrap();
    assert_eq!(after_reject.status, LearningStatus::Rejected);
    assert_eq!(after_reject.count, 3);
    assert!(
        store
            .list(Some(LearningStatus::Pending))
            .unwrap()
            .is_empty()
    );

    let accepted_pair = store
        .record_observation(LearningObservation {
            misheard: "say so".to_owned(),
            canonical: "VoiceDeck".to_owned(),
            language: None,
            source: LearningSource::HistoryEdit,
            weight: 3,
            min_occurrences: 3,
            min_distinct_days: 1,
            observed_at_ms: 2 * DAY_MS,
            history_id: Some(HistoryId::new("h-3")),
        })
        .unwrap();
    assert!(
        store
            .set_status(&accepted_pair.id, LearningStatus::Accepted)
            .unwrap()
    );

    let repeated = store
        .record_observation(LearningObservation {
            misheard: "Say So".to_owned(),
            canonical: "VoiceDeck".to_owned(),
            language: None,
            source: LearningSource::HistoryEdit,
            weight: 3,
            min_occurrences: 3,
            min_distinct_days: 1,
            observed_at_ms: 3 * DAY_MS,
            history_id: Some(HistoryId::new("h-4")),
        })
        .unwrap();
    assert_eq!(repeated.status, LearningStatus::Accepted);

    assert_eq!(store.remove_accepted_for_canonical("voicedeck").unwrap(), 1);
    assert_eq!(store.list(Some(LearningStatus::Rejected)).unwrap().len(), 1);
    assert_eq!(store.list(Some(LearningStatus::Accepted)).unwrap().len(), 0);
}

#[test]
fn pending_candidates_expire_and_can_be_reobserved_and_cleared() {
    let folder = Folder::new();
    let store = LearningFile::open(&folder.join("learning.db")).unwrap();

    let old = store
        .record_observation(LearningObservation {
            misheard: "oldword".to_owned(),
            canonical: "OldWord".to_owned(),
            language: None,
            source: LearningSource::HistoryEdit,
            weight: 3,
            min_occurrences: 3,
            min_distinct_days: 1,
            observed_at_ms: 10 * DAY_MS,
            history_id: Some(HistoryId::new("h-old")),
        })
        .unwrap();
    let fresh = store
        .record_observation(LearningObservation {
            misheard: "newword".to_owned(),
            canonical: "NewWord".to_owned(),
            language: None,
            source: LearningSource::HistoryEdit,
            weight: 3,
            min_occurrences: 3,
            min_distinct_days: 1,
            observed_at_ms: 50 * DAY_MS,
            history_id: Some(HistoryId::new("h-new")),
        })
        .unwrap();

    assert_eq!(store.expire_pending(25 * DAY_MS).unwrap(), 1);
    assert_eq!(
        store.get(&old.id).unwrap().unwrap().status,
        LearningStatus::Expired
    );
    assert_eq!(
        store.list(Some(LearningStatus::Pending)).unwrap(),
        vec![fresh.clone()]
    );

    let restarted = store
        .record_observation(llm_observation("oldword", "OldWord", 60, 0, "h-re"))
        .unwrap();
    assert_eq!(restarted.id, old.id);
    assert_eq!(restarted.status, LearningStatus::Observing);
    assert_eq!(restarted.count, 1);
    assert_eq!(restarted.distinct_days, 1);
    assert_eq!(restarted.first_seen_ms, 60 * DAY_MS);

    assert!(
        store
            .set_status(&fresh.id, LearningStatus::Rejected)
            .unwrap()
    );
    assert_eq!(store.count_all().unwrap(), 2);
    store.clear().unwrap();
    assert_eq!(store.count_all().unwrap(), 0);
    assert!(store.list(None).unwrap().is_empty());
}

#[test]
fn observing_candidates_expire_after_cutoff_and_restart_on_reobservation() {
    let folder = Folder::new();
    let store = LearningFile::open(&folder.join("learning.db")).unwrap();

    let stale_observing = store
        .record_observation(llm_observation("staledraft", "StaleDraft", 10, 0, "h-1"))
        .unwrap();
    assert_eq!(stale_observing.status, LearningStatus::Observing);

    let fresh_observing = store
        .record_observation(llm_observation("freshdraft", "FreshDraft", 50, 0, "h-2"))
        .unwrap();
    assert_eq!(fresh_observing.status, LearningStatus::Observing);

    let rejected = store
        .record_observation(llm_observation("neveragain", "NeverAgain", 5, 0, "h-3"))
        .unwrap();
    assert!(
        store
            .set_status(&rejected.id, LearningStatus::Rejected)
            .unwrap()
    );

    let accepted = store
        .record_observation(llm_observation("alreadyin", "AlreadyIn", 5, 0, "h-4"))
        .unwrap();
    assert!(
        store
            .set_status(&accepted.id, LearningStatus::Accepted)
            .unwrap()
    );

    assert_eq!(store.expire_pending(25 * DAY_MS).unwrap(), 1);
    assert_eq!(
        store.get(&stale_observing.id).unwrap().unwrap().status,
        LearningStatus::Expired
    );
    assert_eq!(
        store.get(&fresh_observing.id).unwrap().unwrap().status,
        LearningStatus::Observing
    );
    assert_eq!(
        store.get(&rejected.id).unwrap().unwrap().status,
        LearningStatus::Rejected
    );
    assert_eq!(
        store.get(&accepted.id).unwrap().unwrap().status,
        LearningStatus::Accepted
    );

    let restarted = store
        .record_observation(llm_observation("staledraft", "StaleDraft", 60, 0, "h-5"))
        .unwrap();
    assert_eq!(restarted.id, stale_observing.id);
    assert_eq!(restarted.status, LearningStatus::Observing);
    assert_eq!(restarted.count, 1);
    assert_eq!(restarted.distinct_days, 1);
    assert_eq!(restarted.first_seen_ms, 60 * DAY_MS);
    assert_eq!(restarted.last_seen_ms, 60 * DAY_MS);
}
