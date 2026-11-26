use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use dictation_api::HistoryStore;
use dictation_types::{
    HistoryEntry, HistoryId, HistoryQuery, Languages, ModeId, SkippedFallback, StageTimings,
    Transcript, TranscriptId,
};
use storage::HistoryFile;

/// A fresh folder for each test, so tests running at once do not share a file; deleted when the
/// test ends.
struct Folder(PathBuf);

impl Folder {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "storage-test-{}-{}",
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

fn entry(id: &str, at_ms: u64, raw: &str, final_text: Option<&str>, mode: &str) -> HistoryEntry {
    let mut transcript = Transcript::new(
        TranscriptId::new(format!("t-{id}")),
        raw,
        Languages::parse("zh+en").unwrap(),
    );
    transcript.final_text = final_text.map(str::to_owned);
    transcript.audio_duration_ms = 1_500;
    HistoryEntry::new(HistoryId::new(id), transcript, ModeId::new(mode), at_ms)
}

fn ids(entries: &[HistoryEntry]) -> Vec<&str> {
    entries.iter().map(|entry| entry.id.as_str()).collect()
}

#[test]
fn an_entry_comes_back_as_it_was_kept_after_reopening_the_file() {
    let folder = Folder::new();
    let path = folder.join("history.db");
    let kept = entry("a", 1_000, "嗯，明天开会", Some("明天开会"), "dictate");
    HistoryFile::open(&path)
        .unwrap()
        .append(kept.clone())
        .unwrap();
    let history = HistoryFile::open(&path).unwrap();
    assert_eq!(history.get(&HistoryId::new("a")).unwrap(), Some(kept));
    assert_eq!(history.get(&HistoryId::new("missing")).unwrap(), None);
}

#[test]
fn search_finds_text_in_any_case_and_script_newest_first_a_page_at_a_time() {
    let folder = Folder::new();
    let history = HistoryFile::open(&folder.join("history.db")).unwrap();
    history
        .append(entry("a", 1, "Über das Wetter", None, "dictate"))
        .unwrap();
    history
        .append(entry("b", 2, "uh 明天开会", Some("明天开会"), "dictate"))
        .unwrap();
    history
        .append(entry("c", 3, "50% done", None, "ask"))
        .unwrap();
    history
        .append(entry("d", 4, "500 done", None, "dictate"))
        .unwrap();
    let search = |text: Option<&str>, mode: Option<&str>| {
        history
            .search(&HistoryQuery {
                search_text: text.map(str::to_owned),
                mode_id: mode.map(ModeId::new),
                limit: None,
                offset: None,
            })
            .unwrap()
    };
    assert_eq!(ids(&search(None, None)), ["d", "c", "b", "a"]);
    assert_eq!(ids(&search(Some("über"), None)), ["a"]);
    assert_eq!(ids(&search(Some("开会"), None)), ["b"]);
    assert_eq!(ids(&search(Some("0%"), None)), ["c"]);
    assert_eq!(ids(&search(Some("done"), Some("dictate"))), ["d"]);
    let page = history
        .search(&HistoryQuery {
            limit: Some(2),
            offset: Some(1),
            ..HistoryQuery::default()
        })
        .unwrap();
    assert_eq!(ids(&page), ["c", "b"]);
}

#[test]
fn stats_delete_and_clear_go_by_what_is_kept() {
    let folder = Folder::new();
    let history = HistoryFile::open(&folder.join("history.db")).unwrap();
    history
        .append(entry("a", 1, "hello", None, "dictate"))
        .unwrap();
    history
        .append(entry("b", 2, "uh hi", Some("hi"), "dictate"))
        .unwrap();
    let stats = history.stats().unwrap();
    assert_eq!(stats.total_entries, 2);
    assert_eq!(stats.total_audio_duration_ms, 3_000);
    assert_eq!(stats.total_characters, 7);
    assert!(history.delete(&HistoryId::new("a")).unwrap());
    assert!(!history.delete(&HistoryId::new("a")).unwrap());
    history.clear().unwrap();
    assert_eq!(history.stats().unwrap().total_entries, 0);
}

#[test]
fn expired_recordings_are_deleted_and_their_text_kept() {
    let folder = Folder::new();
    let history = HistoryFile::open(&folder.join("history.db")).unwrap();
    let recording = |name: &str| {
        let path = folder.join(name);
        std::fs::write(&path, b"audio").unwrap();
        path.to_string_lossy().into_owned()
    };
    let (old, new) = (recording("old.wav"), recording("new.wav"));
    history
        .append(entry("a", 1_000, "old", None, "dictate").with_audio_path(&old))
        .unwrap();
    history
        .append(entry("b", 9_000, "new", None, "dictate").with_audio_path(&new))
        .unwrap();
    assert_eq!(history.prune_expired_audio(5_000).unwrap(), 1);
    assert!(!std::path::Path::new(&old).exists());
    assert!(std::path::Path::new(&new).exists());
    let kept = history.get(&HistoryId::new("a")).unwrap().unwrap();
    assert_eq!(
        (kept.transcript.raw_text.as_str(), kept.audio_path),
        ("old", None)
    );
    history.delete(&HistoryId::new("b")).unwrap();
    assert!(
        !std::path::Path::new(&new).exists(),
        "a deleted entry takes its recording"
    );
}

#[test]
fn updating_final_text_persists_new_text_and_recalculates_character_count() {
    let folder = Folder::new();
    let path = folder.join("history.db");
    let history = HistoryFile::open(&path).unwrap();
    history
        .append(
            entry(
                "a",
                1_000,
                "raw kubernetis",
                Some("use kubernetis"),
                "dictation",
            )
            .with_inserted(false),
        )
        .unwrap();

    let updated = history
        .update_final_text(&HistoryId::new("a"), "  use Kubernetes  ")
        .unwrap()
        .expect("entry exists");
    assert_eq!(
        updated.transcript.final_text.as_deref(),
        Some("use Kubernetes")
    );
    assert_eq!(updated.transcript.raw_text, "raw kubernetis");
    assert!(!updated.inserted);
    assert_eq!(updated.character_count, "use Kubernetes".chars().count());
    assert_eq!(
        history.stats().unwrap().total_characters,
        "use Kubernetes".chars().count()
    );

    let missing = history
        .update_final_text(&HistoryId::new("missing"), "anything")
        .unwrap();
    assert!(missing.is_none());

    assert!(
        history
            .update_final_text(&HistoryId::new("a"), "   ")
            .is_err()
    );

    let reopened = HistoryFile::open(&path).unwrap();
    let loaded = reopened.get(&HistoryId::new("a")).unwrap().unwrap();
    assert_eq!(loaded, updated);
}

#[test]
fn uninserted_entries_roundtrip_and_v1_databases_migrate_with_inserted_true() {
    let folder = Folder::new();
    let path = folder.join("v1.db");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE history (
                id TEXT PRIMARY KEY,
                transcript_id TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                mode_id TEXT NOT NULL,
                raw_text TEXT NOT NULL,
                final_text TEXT,
                languages TEXT NOT NULL,
                audio_duration_ms INTEGER NOT NULL,
                audio_path TEXT,
                character_count INTEGER NOT NULL
            );
            CREATE INDEX history_by_time ON history (created_at_ms);
            INSERT INTO history VALUES ('legacy', 't-legacy', 100, 'dictation', 'old', 'old', 'en', 500, NULL, 3);
            PRAGMA user_version = 1;",
        )
        .unwrap();
    }

    let history = HistoryFile::open(&path).unwrap();
    let legacy = history.get(&HistoryId::new("legacy")).unwrap().unwrap();
    assert!(
        legacy.inserted,
        "migrated legacy entries default to inserted"
    );

    let failed = entry(
        "failed",
        2_000,
        "not placed",
        Some("not placed"),
        "dictation",
    )
    .with_inserted(false);
    history.append(failed.clone()).unwrap();
    drop(history);

    let reopened = HistoryFile::open(&path).unwrap();
    let loaded = reopened.get(&HistoryId::new("failed")).unwrap().unwrap();
    assert_eq!(loaded, failed);
    assert!(!loaded.inserted);
}

#[test]
fn history_preserves_transcript_timings_across_reopen() {
    let folder = Folder::new();
    let path = folder.join("timings.db");
    let mut kept = entry("timed", 3_000, "hello", Some("hello"), "dictation");
    let mut timings = StageTimings::default();
    timings.record("model_load", 45);
    timings.record("asr", 120);
    timings.record("clean", 2);
    timings.record("insert", 15);
    timings.total_ms = Some(185);
    kept.transcript.timings = timings.clone();

    HistoryFile::open(&path)
        .unwrap()
        .append(kept.clone())
        .unwrap();
    let reopened = HistoryFile::open(&path).unwrap();
    let loaded = reopened.get(&HistoryId::new("timed")).unwrap().unwrap();
    assert_eq!(loaded.transcript.timings, timings);
}

#[test]
fn v2_databases_migrate_with_null_trace_columns_and_new_entries_roundtrip_trace_fields() {
    let folder = Folder::new();
    let path = folder.join("v2.db");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE history (
                id TEXT PRIMARY KEY,
                transcript_id TEXT NOT NULL,
                created_at_ms INTEGER NOT NULL,
                mode_id TEXT NOT NULL,
                raw_text TEXT NOT NULL,
                final_text TEXT,
                languages TEXT NOT NULL,
                audio_duration_ms INTEGER NOT NULL,
                audio_path TEXT,
                character_count INTEGER NOT NULL,
                inserted INTEGER NOT NULL DEFAULT 1
            );
            CREATE INDEX history_by_time ON history (created_at_ms);
            INSERT INTO history VALUES ('old-v2', 't-v2', 500, 'dictation', 'old text', 'old text', 'en', 900, NULL, 8, 1);
            PRAGMA user_version = 2;",
        )
        .unwrap();
    }

    let history = HistoryFile::open(&path).unwrap();
    let old = history.get(&HistoryId::new("old-v2")).unwrap().unwrap();
    assert_eq!(old.engine, None);
    assert_eq!(old.model, None);
    assert_eq!(old.used_fallback, None);
    assert_eq!(old.primary_failure_kind, None);
    assert!(old.skipped_fallbacks.is_empty());
    assert_eq!(old.insert_method, None);
    assert_eq!(old.transcript.timings, StageTimings::default());

    let mut timings = StageTimings::default();
    timings.record("asr", 210);
    timings.record("clean", 3);
    timings.record("insert", 14);
    timings.total_ms = Some(230);
    let skipped = vec![SkippedFallback {
        engine: "local-de".to_owned(),
        reason: "unsupported language: en".to_owned(),
    }];
    let mut traced = entry("traced", 4_000, "raw", Some("final"), "translate")
        .with_engine("sherpa-onnx")
        .with_model("sense-voice-small-int8")
        .with_used_fallback(true)
        .with_primary_failure_kind("timeout")
        .with_skipped_fallbacks(skipped.clone())
        .with_insert_method("clipboard-fallback");
    traced.transcript.timings = timings.clone();
    history.append(traced.clone()).unwrap();

    let edited = history
        .update_final_text(&HistoryId::new("traced"), "edited final")
        .unwrap()
        .unwrap();
    assert_eq!(edited.engine.as_deref(), Some("sherpa-onnx"));
    assert_eq!(edited.model.as_deref(), Some("sense-voice-small-int8"));
    assert_eq!(edited.used_fallback, Some(true));
    assert_eq!(edited.primary_failure_kind.as_deref(), Some("timeout"));
    assert_eq!(edited.skipped_fallbacks, skipped);
    assert_eq!(edited.insert_method.as_deref(), Some("clipboard-fallback"));
    assert_eq!(edited.transcript.timings, timings);
    drop(history);

    let reopened = HistoryFile::open(&path).unwrap();
    let loaded = reopened.get(&HistoryId::new("traced")).unwrap().unwrap();
    assert_eq!(loaded, edited);

    let conn = rusqlite::Connection::open(&path).unwrap();
    let version: i64 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, 3);
    type RawTraceRow = (
        Option<String>,
        Option<String>,
        Option<i64>,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
    );
    let legacy_nulls: RawTraceRow = conn
        .query_row(
            "SELECT engine, model, used_fallback, primary_failure_kind, skipped_fallbacks, \
             insert_method, stage_timings FROM history WHERE id = 'old-v2'",
            [],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                ))
            },
        )
        .unwrap();
    assert_eq!(legacy_nulls, (None, None, None, None, None, None, None));

    type RawPresentRow = (String, String, i64, String, String, String, String);
    let raw_row: RawPresentRow = conn
        .query_row(
            "SELECT engine, model, used_fallback, primary_failure_kind, skipped_fallbacks, \
             insert_method, stage_timings FROM history WHERE id = 'traced'",
            [],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                ))
            },
        )
        .unwrap();
    assert_eq!(raw_row.0, "sherpa-onnx");
    assert_eq!(raw_row.1, "sense-voice-small-int8");
    assert_eq!(raw_row.2, 1);
    assert_eq!(raw_row.3, "timeout");
    assert!(raw_row.4.contains("\"local-de\""));
    assert!(raw_row.4.contains("unsupported language: en"));
    assert_eq!(raw_row.5, "clipboard-fallback");
    assert!(raw_row.6.contains("\"asr\""));
    assert!(raw_row.6.contains("\"total_ms\":230"));
}

#[test]
fn expired_entries_and_their_recordings_are_deleted_while_newer_ones_stay() {
    let folder = Folder::new();
    let history = HistoryFile::open(&folder.join("history.db")).unwrap();

    let old_wav = folder.join("old.wav");
    let old_mp3 = folder.join("old.mp3");
    let missing_old = folder.join("already-gone.wav");
    let fresh_mp3 = folder.join("fresh.mp3");
    std::fs::write(&old_wav, b"wav-bytes").unwrap();
    std::fs::write(&old_mp3, b"mp3-bytes").unwrap();
    std::fs::write(&fresh_mp3, b"fresh-mp3-bytes").unwrap();

    history
        .append(
            entry("old-1", 1_000, "old wav", None, "dictate")
                .with_audio_path(old_wav.to_string_lossy()),
        )
        .unwrap();
    history
        .append(
            entry("old-2", 2_000, "old mp3", None, "dictate")
                .with_audio_path(old_mp3.to_string_lossy()),
        )
        .unwrap();
    history
        .append(
            entry("old-3", 3_000, "old missing file", None, "dictate")
                .with_audio_path(missing_old.to_string_lossy()),
        )
        .unwrap();
    history
        .append(entry("old-text-only", 4_000, "no audio", None, "dictate"))
        .unwrap();
    history
        .append(
            entry("fresh-at-cutoff", 5_000, "on cutoff", None, "dictate")
                .with_audio_path(fresh_mp3.to_string_lossy()),
        )
        .unwrap();

    assert_eq!(history.prune_expired_entries(5_000).unwrap(), 4);
    assert!(!old_wav.exists());
    assert!(!old_mp3.exists());
    assert!(fresh_mp3.exists());

    let remaining = history.search(&HistoryQuery::default()).unwrap();
    assert_eq!(ids(&remaining), ["fresh-at-cutoff"]);
    assert_eq!(
        remaining[0].audio_path.as_deref(),
        Some(fresh_mp3.to_string_lossy().as_ref())
    );
    assert_eq!(history.prune_expired_entries(5_000).unwrap(), 0);
}
