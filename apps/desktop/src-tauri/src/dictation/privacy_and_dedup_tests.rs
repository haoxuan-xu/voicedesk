//! Verifies that user dictionary/learning/history failure paths never leak user text into errors
//! or logs, and that errors are logged once at their source without duplicating via `Problem::from`.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::thread::ThreadId;

use dictation_api::{DictionaryStore, HistoryStore, LearningStore};
use dictation_types::{
    AppError, AppResult, CandidateId, ErrorKind, HistoryEntry, HistoryId, Languages,
    LearningCandidate, LearningObservation, LearningSource, LearningStatus, ModeId, Term, TermId,
    TermKind, TermSource, Transcript, TranscriptId,
};
use runtime::RuntimeConfig;
use storage::{DictionaryFile, HistoryFile, LearningFile};

use super::dictionary::{add_word, delete_words_syncing_learning, update_word_syncing_learning};
use super::history::{HistoryStorage, edit_entry_text};
use super::learning::accept_candidate;
use super::problem::{Problem, problem};

struct ThreadScopedLogger {
    records: Mutex<Vec<(ThreadId, log::Level, String, String)>>,
}

impl ThreadScopedLogger {
    fn global() -> &'static Self {
        static LOGGER: OnceLock<ThreadScopedLogger> = OnceLock::new();
        LOGGER.get_or_init(|| ThreadScopedLogger {
            records: Mutex::new(Vec::new()),
        })
    }

    fn init() {
        let _ = log::set_logger(Self::global());
        log::set_max_level(log::LevelFilter::Trace);
    }

    fn clear_current_thread() {
        let me = std::thread::current().id();
        Self::global()
            .records
            .lock()
            .unwrap()
            .retain(|(tid, _, _, _)| *tid != me);
    }

    fn take_current_thread() -> Vec<(log::Level, String, String)> {
        let me = std::thread::current().id();
        let mut guard = Self::global().records.lock().unwrap();
        let mut mine = Vec::new();
        guard.retain(|entry| {
            if entry.0 == me {
                mine.push((entry.1, entry.2.clone(), entry.3.clone()));
                false
            } else {
                true
            }
        });
        mine
    }
}

impl log::Log for ThreadScopedLogger {
    fn enabled(&self, _metadata: &log::Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &log::Record<'_>) {
        self.records.lock().unwrap().push((
            std::thread::current().id(),
            record.level(),
            record.target().to_owned(),
            record.args().to_string(),
        ));
    }

    fn flush(&self) {}
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "voicedeck-privacy-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct FailingCleanupLearning;

impl LearningStore for FailingCleanupLearning {
    fn record_observation(&self, _: LearningObservation) -> AppResult<LearningCandidate> {
        Err(AppError::storage("simulated learning write failure"))
    }

    fn list(&self, _: Option<LearningStatus>) -> AppResult<Vec<LearningCandidate>> {
        Ok(Vec::new())
    }

    fn get(&self, _: &CandidateId) -> AppResult<Option<LearningCandidate>> {
        Ok(None)
    }

    fn set_status(&self, _: &CandidateId, _: LearningStatus) -> AppResult<bool> {
        Ok(false)
    }

    fn remove_accepted_for_canonical(&self, _: &str) -> AppResult<usize> {
        Err(AppError::storage("simulated accepted cleanup failure"))
    }

    fn remove_all_accepted(&self) -> AppResult<usize> {
        Err(AppError::storage("simulated clear accepted failure"))
    }

    fn count_all(&self) -> AppResult<usize> {
        Ok(0)
    }

    fn expire_pending(&self, _: u64) -> AppResult<usize> {
        Ok(0)
    }

    fn clear(&self) -> AppResult<()> {
        Ok(())
    }
}

#[test]
fn term_and_history_failure_paths_never_leak_user_text_into_errors_or_logs() {
    ThreadScopedLogger::init();
    ThreadScopedLogger::clear_current_thread();

    let dir = TempDir::new("term-failures");
    let dictionary = DictionaryFile::open(&dir.0.join("dictionary.db")).unwrap();
    let learning = LearningFile::open(&dir.0.join("learning.db")).unwrap();
    let history = HistoryFile::open(&dir.0.join("history.db")).unwrap();

    let secret_word_a = "SECRET_DICT_ALPHA_111";
    let secret_word_b = "SECRET_DICT_BETA_222";
    let secret_misheard = "SECRET_MISHEARD_333";
    let secret_renamed = "SECRET_RENAMED_444";
    let secret_transcript = "SECRET_TRANSCRIPT_555";

    let first = add_word(&dictionary, secret_word_a, &[]).unwrap();
    let second = add_word(&dictionary, secret_word_b, &[]).unwrap();
    let misheard_entry = Term::new(
        TermId::new("manual-misheard"),
        secret_misheard,
        TermKind::Word,
        None,
    )
    .unwrap()
    .with_source(TermSource::Manual);
    dictionary.upsert_term(misheard_entry).unwrap();

    let err_add = add_word(&dictionary, secret_word_a, &[]).unwrap_err();
    let err_upd =
        update_word_syncing_learning(&dictionary, None, &first.id, secret_word_b, &[]).unwrap_err();

    update_word_syncing_learning(
        &dictionary,
        Some(&FailingCleanupLearning),
        &first.id,
        secret_renamed,
        &[],
    )
    .unwrap();
    delete_words_syncing_learning(&dictionary, Some(&FailingCleanupLearning), &[second.id])
        .unwrap();

    let obs = LearningObservation {
        misheard: secret_misheard.to_owned(),
        canonical: secret_word_a.to_owned(),
        language: None,
        source: LearningSource::HistoryEdit,
        weight: 1,
        min_occurrences: 1,
        min_distinct_days: 1,
        observed_at_ms: 1_000,
        history_id: None,
    };
    let candidate = learning.record_observation(obs).unwrap();
    let err_accept = accept_candidate(&learning, &dictionary, candidate.id.as_str()).unwrap_err();
    assert_eq!(err_accept.kind, ErrorKind::AlreadyExists);

    let learning_config = RuntimeConfig::bundled().unwrap().learning;
    let ask_transcript = Transcript::new(
        TranscriptId::new("t-ask"),
        secret_transcript,
        Languages::parse("en").unwrap(),
    )
    .with_final_text("answer");
    history
        .append(HistoryEntry::new(
            HistoryId::new("h-ask"),
            ask_transcript,
            ModeId::new("ask"),
            1_000,
        ))
        .unwrap();
    let err_ask_edit = edit_entry_text(
        &history,
        None,
        None,
        &learning_config,
        true,
        "h-ask",
        secret_transcript,
        2_000,
    )
    .unwrap_err();

    let dict_transcript = Transcript::new(
        TranscriptId::new("t-dict"),
        secret_transcript,
        Languages::parse("en").unwrap(),
    )
    .with_final_text(secret_transcript);
    history
        .append(HistoryEntry::new(
            HistoryId::new("h-dict"),
            dict_transcript,
            ModeId::new("dictation"),
            1_000,
        ))
        .unwrap();
    edit_entry_text(
        &history,
        Some(&FailingCleanupLearning),
        Some(&dictionary),
        &learning_config,
        true,
        "h-dict",
        secret_renamed,
        2_000,
    )
    .unwrap();

    for err in [&err_add, &err_upd, &err_accept, &err_ask_edit] {
        let _ = Problem::from(err);
    }

    let logs = ThreadScopedLogger::take_current_thread();
    let forbidden = [
        secret_word_a,
        secret_word_b,
        secret_misheard,
        secret_renamed,
        secret_transcript,
    ];
    for needle in forbidden {
        for err in [&err_add, &err_upd, &err_accept, &err_ask_edit] {
            assert!(
                !err.message.contains(needle),
                "error message leaked user content '{needle}': {}",
                err.message
            );
        }
        for (level, target, msg) in &logs {
            assert!(
                !msg.contains(needle),
                "log [{level}][{target}] leaked user content '{needle}': {msg}"
            );
        }
    }
}

#[test]
fn errors_are_logged_once_at_source_and_problem_conversion_never_duplicates_logs() {
    ThreadScopedLogger::init();
    ThreadScopedLogger::clear_current_thread();

    let dir = TempDir::new("dedup-history");
    let storage = HistoryStorage::open(&dir.0);
    assert!(storage.file.is_none());

    for _ in 0..5 {
        let _ = storage.require();
        let _ = Problem::from(&AppError::storage("repeated setup failure"));
        let _ = problem(AppError::internal("repeated problem conversion"));
    }

    let logs = ThreadScopedLogger::take_current_thread();
    let error_lines: Vec<_> = logs
        .iter()
        .filter(|(level, _, _)| *level == log::Level::Error)
        .collect();
    assert_eq!(
        error_lines.len(),
        1,
        "expected exactly one Error log for the startup open failure, got: {error_lines:?}"
    );
}
