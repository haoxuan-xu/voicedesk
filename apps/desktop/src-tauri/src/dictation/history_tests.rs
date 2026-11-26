use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use audio::{AudioConfig, encode_audio};
use dictation_api::HistoryStore;
use dictation_types::{
    AudioChunk, AudioFormat, ErrorKind, HistoryEntry, HistoryId, Languages, ModeId, Transcript,
    TranscriptId,
};
use storage::HistoryFile;

use super::*;

struct TempFolder(PathBuf);

impl TempFolder {
    fn new(label: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "voicedeck-history-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn join(&self, part: &str) -> PathBuf {
        self.0.join(part)
    }
}

impl Drop for TempFolder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn sample_wav_bytes() -> Vec<u8> {
    let config = AudioConfig::bundled().unwrap();
    let sample_rate_hz = config.resampling.min_sample_rate_hz;
    let chunk = AudioChunk::new(vec![0.0, 1.0, -1.0, 0.0], sample_rate_hz, 1);
    encode_audio(&chunk, AudioFormat::WavPcm16, &config.encoding).unwrap()
}

fn entry(id: &str, text: &str, audio_path: Option<&Path>) -> HistoryEntry {
    let mut transcript = Transcript::new(
        TranscriptId::new(format!("t-{id}")),
        text,
        Languages::parse("en").unwrap(),
    );
    transcript.final_text = Some(text.to_owned());
    let base = HistoryEntry::new(HistoryId::new(id), transcript, ModeId::new("dictation"), 1);
    match audio_path {
        Some(path) => base.with_audio_path(path.to_string_lossy()),
        None => base,
    }
}

#[test]
fn read_recording_reads_valid_audio_inside_recordings_dir() {
    let folder = TempFolder::new("read-valid");
    let recordings = folder.join("recordings");
    fs::create_dir_all(&recordings).unwrap();
    let history = HistoryFile::open(&folder.join("history.db")).unwrap();

    let wav = sample_wav_bytes();
    let audio_file = recordings.join("entry-1.wav");
    fs::write(&audio_file, &wav).unwrap();
    history
        .append(entry("entry-1", "Hello world", Some(&audio_file)))
        .unwrap();

    let read = read_entry_audio_bytes(&recordings, &history, &HistoryId::new("entry-1")).unwrap();
    assert_eq!(read, wav);
}

#[test]
fn read_recording_rejects_paths_outside_recordings_dir_traversal_and_symlinks() {
    let folder = TempFolder::new("read-security");
    let recordings = folder.join("recordings");
    fs::create_dir_all(&recordings).unwrap();
    let history = HistoryFile::open(&folder.join("history.db")).unwrap();

    let secret = folder.join("secret.txt");
    fs::write(&secret, b"top-secret").unwrap();

    history
        .append(entry("outside", "Outside", Some(&secret)))
        .unwrap();
    let err = read_entry_audio_bytes(&recordings, &history, &HistoryId::new("outside"))
        .expect_err("outside path must be rejected");
    assert_eq!(err.kind, ErrorKind::Validation);

    let relative = HistoryEntry::new(
        HistoryId::new("relative"),
        Transcript::new(
            TranscriptId::new("t-rel"),
            "Relative",
            Languages::parse("en").unwrap(),
        ),
        ModeId::new("dictation"),
        1,
    )
    .with_audio_path("../secret.txt");
    history.append(relative).unwrap();
    let err = read_entry_audio_bytes(&recordings, &history, &HistoryId::new("relative"))
        .expect_err("relative traversal must be rejected");
    assert_eq!(err.kind, ErrorKind::Validation);

    let traversed = recordings.join("..").join("secret.txt");
    history
        .append(entry("traversal", "Traversal", Some(&traversed)))
        .unwrap();
    let err = read_entry_audio_bytes(&recordings, &history, &HistoryId::new("traversal"))
        .expect_err("parent dir traversal must be rejected");
    assert_eq!(err.kind, ErrorKind::Validation);

    let nested_dir = recordings.join("nested");
    fs::create_dir_all(&nested_dir).unwrap();
    history
        .append(entry("dir", "Dir", Some(&nested_dir)))
        .unwrap();
    let err = read_entry_audio_bytes(&recordings, &history, &HistoryId::new("dir"))
        .expect_err("directory must be rejected");
    assert_eq!(err.kind, ErrorKind::Validation);

    #[cfg(unix)]
    {
        let link = recordings.join("escape.wav");
        std::os::unix::fs::symlink(&secret, &link).unwrap();
        history
            .append(entry("symlink", "Symlink", Some(&link)))
            .unwrap();
        let err = read_entry_audio_bytes(&recordings, &history, &HistoryId::new("symlink"))
            .expect_err("symlink escaping recordings dir must be rejected");
        assert_eq!(err.kind, ErrorKind::Validation);
    }

    let missing = recordings.join("missing.wav");
    history
        .append(entry("missing", "Missing", Some(&missing)))
        .unwrap();
    let err = read_entry_audio_bytes(&recordings, &history, &HistoryId::new("missing"))
        .expect_err("missing file must return not found");
    assert_eq!(err.kind, ErrorKind::NotFound);

    history
        .append(entry("no-audio", "Text only", None))
        .unwrap();
    assert_eq!(
        read_entry_audio_bytes(&recordings, &history, &HistoryId::new("no-audio"))
            .unwrap_err()
            .kind,
        ErrorKind::NotFound
    );
    assert_eq!(
        read_entry_audio_bytes(&recordings, &history, &HistoryId::new("unknown"))
            .unwrap_err()
            .kind,
        ErrorKind::NotFound
    );
}

#[test]
fn deleting_and_clearing_history_removes_recordings_from_disk() {
    let folder = TempFolder::new("delete-removes-audio");
    let recordings = folder.join("recordings");
    fs::create_dir_all(&recordings).unwrap();
    let history = HistoryFile::open(&folder.join("history.db")).unwrap();

    let wav = sample_wav_bytes();
    let first = recordings.join("one.wav");
    let second = recordings.join("two.wav");
    fs::write(&first, &wav).unwrap();
    fs::write(&second, &wav).unwrap();

    history.append(entry("one", "First", Some(&first))).unwrap();
    history
        .append(entry("two", "Second", Some(&second)))
        .unwrap();

    assert!(history.delete(&HistoryId::new("one")).unwrap());
    assert!(!first.exists(), "deleted entry must remove its recording");
    assert!(second.exists(), "other entry's recording must stay");

    history.clear().unwrap();
    assert!(
        !second.exists(),
        "clearing history must remove remaining recordings"
    );
}

#[test]
fn export_helpers_copy_validated_recording_and_write_utf8_text() {
    let folder = TempFolder::new("export-helpers");
    let recordings = folder.join("recordings");
    let exports = folder.join("exports");
    fs::create_dir_all(&recordings).unwrap();
    fs::create_dir_all(&exports).unwrap();
    let history = HistoryFile::open(&folder.join("history.db")).unwrap();

    let wav = sample_wav_bytes();
    let source = recordings.join("clip.wav");
    fs::write(&source, &wav).unwrap();
    history
        .append(entry("clip", "Clip text", Some(&source)))
        .unwrap();

    let resolved = resolve_entry_recording(&recordings, &history, &HistoryId::new("clip")).unwrap();
    let (name_added, ext) = suggested_audio_filename("voicedeck-20260101-120000", &resolved);
    assert_eq!(name_added, "voicedeck-20260101-120000.wav");
    assert_eq!(ext.as_deref(), Some("wav"));
    let (name_kept, _) = suggested_audio_filename("voicedeck-20260101-120000.wav", &resolved);
    assert_eq!(name_kept, "voicedeck-20260101-120000.wav");

    let dest_audio = exports.join(&name_added);
    copy_recording_to(&resolved, &dest_audio).unwrap();
    assert_eq!(fs::read(&dest_audio).unwrap(), wav);

    copy_recording_to(&resolved, &resolved).unwrap();
    assert_eq!(fs::read(&resolved).unwrap(), wav);

    let dest_text = exports.join("voicedeck-text.txt");
    let content = "First line\n\nSecond line with UTF-8: cafe\u{0301} — na\u{00ef}ve.\n";
    write_text_export(&dest_text, content).unwrap();
    assert_eq!(fs::read_to_string(&dest_text).unwrap(), content);
}

#[test]
fn prune_for_retention_keeps_on_none_prunes_older_on_days_and_clears_all_on_zero() {
    let folder = TempFolder::new("prune-retention");
    let recordings = folder.join("recordings");
    fs::create_dir_all(&recordings).unwrap();
    let history = HistoryFile::open(&folder.join("history.db")).unwrap();

    let wav = sample_wav_bytes();
    let older_file = recordings.join("older.wav");
    let newer_file = recordings.join("newer.wav");
    fs::write(&older_file, &wav).unwrap();
    fs::write(&newer_file, &wav).unwrap();

    let now_ms = u64::from(u32::MAX);
    let one_day_ago = runtime::audio_retention_cutoff_ms(now_ms, Some(1)).unwrap();

    let mut older_entry = entry("older", "Older text", Some(&older_file));
    older_entry.created_at_ms = one_day_ago.saturating_sub(1);
    let mut newer_entry = entry("newer", "Newer text", Some(&newer_file));
    newer_entry.created_at_ms = now_ms;
    history.append(older_entry).unwrap();
    history.append(newer_entry).unwrap();

    assert_eq!(runtime::audio_retention_cutoff_ms(now_ms, None), None);
    assert!(older_file.exists() && newer_file.exists());

    assert_eq!(history.prune_expired_audio(one_day_ago).unwrap(), 1);
    assert!(!older_file.exists());
    assert!(newer_file.exists());
    let older_saved = history.get(&HistoryId::new("older")).unwrap().unwrap();
    assert_eq!(older_saved.audio_path, None);
    assert_eq!(older_saved.transcript.effective_text(), "Older text");

    let zero_cutoff = runtime::audio_retention_cutoff_ms(now_ms, Some(0)).unwrap();
    assert_eq!(history.prune_expired_audio(zero_cutoff).unwrap(), 1);
    assert!(!newer_file.exists());
    let newer_saved = history.get(&HistoryId::new("newer")).unwrap().unwrap();
    assert_eq!(newer_saved.audio_path, None);
    assert_eq!(newer_saved.transcript.effective_text(), "Newer text");
}

#[test]
fn audio_retention_days_distinguishes_legacy_missing_off_days_and_forever() {
    let product = configuration::ProductConfig::from_json(PRODUCT_FILE).unwrap();
    let app_initial = crate::app_config().initial_settings;
    let initial = product.initial_settings.audio_retention_days;
    assert!(initial.is_some());

    let new_user =
        SavedDictation::for_new_user(&product, &app_initial, vec!["en".to_owned()]).unwrap();
    assert_eq!(new_user.audio_retention_days, Some(initial));
    assert_eq!(
        new_user
            .apply(&product, &app_initial)
            .unwrap()
            .settings
            .audio_retention_days,
        initial
    );

    let legacy_json = r#"{
        "languages": ["en"],
        "model": null,
        "microphone": null,
        "insertMethod": "paste-with-clipboard-restore",
        "pasteRestoreWaits": {
            "quietAfterReadMs": null,
            "unreadTimeoutMs": null,
            "afterFailedPasteMs": null
        },
        "modelIdleUnloadSecs": 300,
        "hotkeys": [],
        "removeFillers": true,
        "customFillers": []
    }"#;
    let mut legacy: SavedDictation = serde_json::from_str(legacy_json).unwrap();
    assert_eq!(legacy.audio_retention_days, None);
    assert_eq!(
        legacy
            .apply(&product, &app_initial)
            .unwrap()
            .settings
            .audio_retention_days,
        initial
    );
    legacy.fill_missing_defaults(&product, configuration::DesktopPlatform::current());
    assert_eq!(legacy.audio_retention_days, Some(initial));

    for (raw_json, expected) in [
        (serde_json::json!(0), Some(0)),
        (serde_json::json!(2), Some(2)),
        (serde_json::Value::Null, None),
    ] {
        let mut value = serde_json::to_value(&new_user).unwrap();
        value["audioRetentionDays"] = raw_json.clone();
        let restored: SavedDictation = serde_json::from_value(value).unwrap();
        assert_eq!(restored.audio_retention_days, Some(expected));
        assert_eq!(
            serde_json::to_value(&restored).unwrap()["audioRetentionDays"],
            raw_json
        );
        assert_eq!(
            restored
                .apply(&product, &app_initial)
                .unwrap()
                .settings
                .audio_retention_days,
            expected
        );
    }
}

#[test]
fn opening_valid_history_file_succeeds_without_failure() {
    let dir = TempFolder::new("valid");
    let opened = HistoryStorage::open(&dir.join("history.db"));
    assert!(opened.file.is_some());
    assert!(opened.open_failure.is_none());
    assert!(opened.require().is_ok());
}

#[test]
fn opening_directory_or_corrupted_history_file_records_storage_problem() {
    let dir = TempFolder::new("invalid");

    let blocked_path = dir.join("blocked-history.db");
    fs::create_dir(&blocked_path).unwrap();
    let blocked = HistoryStorage::open(&blocked_path);
    assert!(blocked.file.is_none());
    let blocked_problem = blocked
        .open_failure
        .clone()
        .expect("directory path must record an open failure");
    assert_eq!(
        serde_json::to_value(&blocked_problem).unwrap(),
        serde_json::json!({ "reason": "storage", "permission": null }),
    );
    assert_eq!(blocked.require().err(), Some(blocked_problem));

    let corrupt_path = dir.join("corrupt-history.db");
    fs::write(&corrupt_path, b"not a valid database").unwrap();
    let corrupt = HistoryStorage::open(&corrupt_path);
    assert!(corrupt.file.is_none());
    let corrupt_problem = corrupt
        .open_failure
        .clone()
        .expect("corrupted history file must record an open failure");
    assert_eq!(
        serde_json::to_value(&corrupt_problem).unwrap(),
        serde_json::json!({ "reason": "storage", "permission": null }),
    );
    assert_eq!(corrupt.require().err(), Some(corrupt_problem));
}

#[test]
fn editing_unavailable_history_returns_open_failure_problem() {
    let dir = TempFolder::new("edit-unavailable");
    let blocked_path = dir.join("blocked-history.db");
    fs::create_dir(&blocked_path).unwrap();

    let blocked = HistoryStorage::open(&blocked_path);
    let expected = blocked
        .open_failure
        .clone()
        .expect("directory path must record an open failure");
    let learning_config = RuntimeConfig::bundled().unwrap().learning;

    let err = edit_entry_in_storage(
        &blocked,
        None,
        None,
        &learning_config,
        false,
        "entry-1",
        "corrected text",
        1,
    )
    .expect_err("editing must fail when history could not be opened");
    assert_eq!(err, expected);
}

#[test]
fn editing_ask_history_entry_is_rejected_without_overwriting_answer() {
    let dir = TempFolder::new("edit-ask");
    let history = HistoryFile::open(&dir.join("history.db")).unwrap();
    let ask_entry = HistoryEntry::new(
        HistoryId::new("ask-1"),
        Transcript::new(
            TranscriptId::new("t-ask"),
            "Original question?",
            Languages::parse("en").unwrap(),
        )
        .with_final_text("Preserved answer."),
        ModeId::new("ask"),
        10,
    )
    .with_inserted(true);
    history.append(ask_entry).unwrap();

    let learning_config = RuntimeConfig::bundled().unwrap().learning;
    let err = edit_entry_text(
        &history,
        None,
        None,
        &learning_config,
        false,
        "ask-1",
        "Edited question?",
        20,
    )
    .expect_err("ask entries must reject editing");
    assert_eq!(err.kind, ErrorKind::Validation);

    let kept = history.get(&HistoryId::new("ask-1")).unwrap().unwrap();
    assert_eq!(kept.transcript.raw_text, "Original question?");
    assert_eq!(
        kept.transcript.final_text.as_deref(),
        Some("Preserved answer.")
    );
}
