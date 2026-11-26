use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use dictation_api::LearningStore;
use dictation_types::{
    HistoryId, InjectionWarning, InsertMethod, InsertOutcome, Languages, LearningSource,
    LearningStatus, PasteRead, Term, TermId, TermKind, Transcript, TranscriptId,
};
use pipeline::DictationOutcome;
use runtime::{
    RuntimeConfig, expire_pending, learning_outcome_eligible, observe_correction,
    observe_history_edit,
};
use storage::LearningFile;

const DAY_MS: u64 = 86_400_000;

struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "runtime-learning-test-{}-{}",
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

fn synthetic_outcome(
    pre: &str,
    post: &str,
    corrected: bool,
    insert: Option<InsertOutcome>,
) -> DictationOutcome {
    let mut transcript = Transcript::new(
        TranscriptId::new("t-1"),
        pre,
        Languages::parse("en").unwrap(),
    );
    transcript.final_text = Some(post.to_owned());
    DictationOutcome {
        transcript,
        insert,
        mode_id: None,
        corrected,
        pre_correction_text: corrected.then(|| pre.to_owned()),
        mode_applied: false,
        truncated: false,
        recorded_audio: None,
    }
}

#[test]
fn eligibility_blocks_unread_fallback_failure_secure_input_and_uncorrected_outcomes() {
    let mut read_ok = InsertOutcome::success(InsertMethod::PasteWithClipboardRestore);
    read_ok.paste_read = Some(PasteRead::Read);
    assert!(learning_outcome_eligible(
        &synthetic_outcome(
            "use kubernetis",
            "use Kubernetes",
            true,
            Some(read_ok.clone())
        ),
        None
    ));

    assert!(!learning_outcome_eligible(
        &synthetic_outcome(
            "use kubernetis",
            "use Kubernetes",
            false,
            Some(read_ok.clone())
        ),
        None
    ));

    assert!(!learning_outcome_eligible(
        &synthetic_outcome("use kubernetis", "use Kubernetes", true, None),
        None
    ));

    let fallback = InsertOutcome::fallback_copied("paste failed", None);
    assert!(!learning_outcome_eligible(
        &synthetic_outcome("use kubernetis", "use Kubernetes", true, Some(fallback)),
        None
    ));

    let mut unread = InsertOutcome::success(InsertMethod::PasteWithClipboardRestore);
    unread.paste_read = Some(PasteRead::Unread);
    assert!(!learning_outcome_eligible(
        &synthetic_outcome("use kubernetis", "use Kubernetes", true, Some(unread)),
        None
    ));

    let mut secure_outcome = read_ok;
    secure_outcome.warning = Some(InjectionWarning::SecureInputActive);
    assert!(!learning_outcome_eligible(
        &synthetic_outcome(
            "use kubernetis",
            "use Kubernetes",
            true,
            Some(secure_outcome),
        ),
        None
    ));

    let copy_only = InsertOutcome::success(InsertMethod::CopyOnly);
    assert!(!learning_outcome_eligible(
        &synthetic_outcome("use kubernetis", "use Kubernetes", true, Some(copy_only)),
        Some(InjectionWarning::SecureInputActive)
    ));
}

#[test]
fn signal_b_and_existing_dictionary_coverage_and_expiry_work_end_to_end() {
    let dir = Folder::new();
    let store = LearningFile::open(&dir.0.join("learning.db")).unwrap();
    let config = RuntimeConfig::bundled().unwrap().learning;

    let existing = Term::new(TermId::new("t-1"), "Kubernetes", TermKind::Word, None)
        .unwrap()
        .with_aliases(["kubernetis"]);
    let skipped = observe_history_edit(
        &store,
        "we use kubernetis here",
        "we use Kubernetes here",
        Some(&Languages::parse("en").unwrap()),
        &[existing],
        &config,
        10 * DAY_MS,
        Some(HistoryId::new("h-1")),
    )
    .unwrap();
    assert!(skipped.is_empty());

    let recorded = observe_history_edit(
        &store,
        "请打开赛搜开始今天的语音记录",
        "请打开 VoiceDeck 开始今天的语音记录",
        Some(&Languages::parse("zh+en").unwrap()),
        &[],
        &config,
        10 * DAY_MS,
        Some(HistoryId::new("h-2")),
    )
    .unwrap();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].misheard, "赛搜");
    assert_eq!(recorded[0].canonical, "VoiceDeck");
    assert_eq!(recorded[0].language, None);
    assert_eq!(recorded[0].source, LearningSource::HistoryEdit);
    assert_eq!(recorded[0].count, config.history_edit_weight);
    assert_eq!(recorded[0].status, LearningStatus::Pending);

    let rewrite = observe_history_edit(
        &store,
        "今天天气很好我们去散步",
        "明天上午九点开项目评审会",
        Some(&Languages::parse("zh").unwrap()),
        &[],
        &config,
        10 * DAY_MS,
        Some(HistoryId::new("h-3")),
    )
    .unwrap();
    assert!(rewrite.is_empty());

    let before_expiry = (10 + u64::from(config.pending_expiry_days)) * DAY_MS;
    assert_eq!(expire_pending(&store, &config, before_expiry).unwrap(), 0);
    let after_expiry = before_expiry + 1;
    assert_eq!(expire_pending(&store, &config, after_expiry).unwrap(), 1);
    assert!(
        store
            .list(Some(LearningStatus::Pending))
            .unwrap()
            .is_empty()
    );

    let mut ok_insert = InsertOutcome::success(InsertMethod::PasteWithClipboardRestore);
    ok_insert.paste_read = Some(PasteRead::Read);
    let direct = observe_correction(
        &store,
        &synthetic_outcome(
            "we use tensor flow daily",
            "we use TensorFlow daily",
            true,
            Some(ok_insert),
        ),
        None,
        &[],
        &config,
        20 * DAY_MS,
        Some(HistoryId::new("h-4")),
    )
    .unwrap();
    assert_eq!(direct.len(), 1);
    assert_eq!(direct[0].misheard, "tensor flow");
    assert_eq!(direct[0].canonical, "TensorFlow");
    assert_eq!(direct[0].status, LearningStatus::Observing);
}
