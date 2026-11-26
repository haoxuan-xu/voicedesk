use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use audio::{AudioConfig, encode_audio};
use configuration::{DesktopPlatform, ProductConfig};
use dictation_api::HistoryStore;
use dictation_types::{
    AudioChunk, AudioFormat, ErrorKind, HistoryEntry, HistoryId, Languages, ModeId, Transcript,
    TranscriptId,
};
use storage::HistoryFile;

use super::{clear_history_and_recordings, open_recordings_folder_with, read_entry_audio_bytes};
use crate::dictation::saved::SavedDictation;

const PRODUCT_FILE: &str = include_str!("../../../../../product.conf.json");

struct TempFolder(PathBuf);

impl TempFolder {
    fn new(label: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "voicedeck-history-settings-{label}-{}-{}",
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

fn entry(id: &str, text: &str, audio_path: Option<&std::path::Path>) -> HistoryEntry {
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
fn saved_history_settings_roundtrip_migrate_and_validate() {
    let product = ProductConfig::from_json(PRODUCT_FILE).unwrap();
    let app_initial = crate::app_config().initial_settings;

    let new_user = SavedDictation::for_new_user(&product, &app_initial, vec!["en".to_owned()])
        .expect("new user settings");
    assert_eq!(
        new_user.history_enabled,
        Some(product.initial_settings.history_enabled)
    );
    assert_eq!(
        new_user.history_retention_days,
        Some(product.initial_settings.history_retention_days)
    );
    assert_eq!(
        new_user.audio_format.as_deref(),
        Some(product.initial_settings.audio_format.as_str())
    );
    let applied = new_user.apply(&product, &app_initial).unwrap();
    assert_eq!(
        applied.settings.history_enabled,
        product.initial_settings.history_enabled
    );
    assert_eq!(
        applied.settings.history_retention_days,
        product.initial_settings.history_retention_days
    );
    assert_eq!(
        applied.settings.audio_format,
        Some(product.initial_settings.audio_format)
    );

    let mut raw = serde_json::to_value(&new_user).unwrap();
    let obj = raw.as_object_mut().unwrap();
    obj.remove("historyEnabled");
    obj.remove("historyRetentionDays");
    obj.remove("audioFormat");
    let mut legacy: SavedDictation = serde_json::from_value(raw).unwrap();
    assert_eq!(legacy.history_enabled, None);
    assert_eq!(legacy.history_retention_days, None);
    assert_eq!(legacy.audio_format, None);
    let applied_legacy = legacy.apply(&product, &app_initial).unwrap();
    assert_eq!(
        applied_legacy.settings.history_enabled,
        product.initial_settings.history_enabled
    );
    assert_eq!(
        applied_legacy.settings.history_retention_days,
        product.initial_settings.history_retention_days
    );
    assert_eq!(
        applied_legacy.settings.audio_format,
        Some(product.initial_settings.audio_format)
    );

    legacy.fill_missing_defaults(&product, DesktopPlatform::current());
    assert_eq!(
        legacy.history_enabled,
        Some(product.initial_settings.history_enabled)
    );
    assert_eq!(
        legacy.history_retention_days,
        Some(product.initial_settings.history_retention_days)
    );
    assert_eq!(
        legacy.audio_format.as_deref(),
        Some(product.initial_settings.audio_format.as_str())
    );

    let mut custom = serde_json::to_value(&new_user).unwrap();
    custom["historyEnabled"] = serde_json::json!(false);
    custom["historyRetentionDays"] = serde_json::Value::Null;
    custom["audioFormat"] = serde_json::json!("mp3");
    let restored: SavedDictation = serde_json::from_value(custom).unwrap();
    assert_eq!(restored.history_enabled, Some(false));
    assert_eq!(restored.history_retention_days, Some(None));
    assert_eq!(restored.audio_format.as_deref(), Some("mp3"));
    let applied_custom = restored.apply(&product, &app_initial).unwrap();
    assert!(!applied_custom.settings.history_enabled);
    assert_eq!(applied_custom.settings.history_retention_days, None);
    assert_eq!(applied_custom.settings.audio_format, Some(AudioFormat::Mp3));

    let mut bad_retention = restored.clone();
    bad_retention.history_retention_days = Some(Some(0));
    let err = bad_retention
        .apply(&product, &app_initial)
        .err()
        .expect("zero history retention must be rejected");
    assert_eq!(err.kind, ErrorKind::Validation);

    let mut bad_format = restored;
    bad_format.audio_format = Some("flac".to_owned());
    let err = bad_format
        .apply(&product, &app_initial)
        .err()
        .expect("unknown audio format must be rejected");
    assert_eq!(err.kind, ErrorKind::Validation);
}

#[test]
fn open_recordings_folder_creates_missing_directory_and_propagates_errors() {
    let dir = TempFolder::new("open-folder");
    let missing = dir.join("nested").join("recordings");
    assert!(!missing.exists());

    let mut opened_path = None;
    open_recordings_folder_with(&missing, |path| {
        opened_path = Some(path.to_path_buf());
        Ok(())
    })
    .expect("opening should create folder first");
    assert!(missing.is_dir());
    assert_eq!(opened_path.as_deref(), Some(missing.as_path()));

    let open_err = open_recordings_folder_with(&missing, |_| Err("file manager failed".to_owned()))
        .expect_err("opener failure must surface");
    assert_eq!(open_err.kind, ErrorKind::Storage);

    let blocked = dir.join("not-a-directory");
    fs::write(&blocked, b"file").unwrap();
    let create_err = open_recordings_folder_with(&blocked, |_| Ok(()))
        .expect_err("file blocking folder must fail");
    assert_eq!(create_err.kind, ErrorKind::Storage);
}

#[test]
fn clear_history_deletes_database_rows_and_all_recording_files_without_following_symlinks() {
    let dir = TempFolder::new("clear-all");
    let recordings = dir.join("recordings");
    fs::create_dir_all(&recordings).unwrap();
    let history = HistoryFile::open(&dir.join("history.db")).unwrap();

    let tracked_wav = recordings.join("tracked.wav");
    let tracked_mp3 = recordings.join("tracked.mp3");
    let orphan_wav = recordings.join("orphan.wav");
    let orphan_tmp = recordings.join("orphan.mp3.tmp");
    fs::write(&tracked_wav, b"wav").unwrap();
    fs::write(&tracked_mp3, b"mp3").unwrap();
    fs::write(&orphan_wav, b"orphan-wav").unwrap();
    fs::write(&orphan_tmp, b"tmp").unwrap();

    let external = dir.join("outside.txt");
    fs::write(&external, b"keep-outside").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&external, recordings.join("escape-link.wav")).unwrap();

    history
        .append(entry("e-1", "One", Some(&tracked_wav)))
        .unwrap();
    history
        .append(entry("e-2", "Two", Some(&tracked_mp3)))
        .unwrap();

    let removed_orphans = clear_history_and_recordings(&history, &recordings).unwrap();
    assert_eq!(removed_orphans, 2);
    assert!(
        history
            .search(&dictation_types::HistoryQuery::default())
            .unwrap()
            .is_empty()
    );
    assert!(recordings.is_dir());
    assert!(!tracked_wav.exists());
    assert!(!tracked_mp3.exists());
    assert!(!orphan_wav.exists());
    assert!(!orphan_tmp.exists());
    assert!(
        external.is_file(),
        "clear_history must never follow symlinks outside recordings_dir"
    );

    let absent = dir.join("absent-recordings");
    assert_eq!(clear_history_and_recordings(&history, &absent).unwrap(), 0);
}

#[test]
fn read_entry_audio_bytes_reads_mp3_and_wav_recordings_without_reencoding() {
    let dir = TempFolder::new("read-mp3-wav");
    let recordings = dir.join("recordings");
    fs::create_dir_all(&recordings).unwrap();
    let history = HistoryFile::open(&dir.join("history.db")).unwrap();

    let config = AudioConfig::bundled().unwrap();
    let samples: Vec<f32> = (0..4_000).map(|i| 0.4 * ((i as f32) * 0.1).sin()).collect();
    let chunk = AudioChunk::new(samples, 16_000, 1);
    let wav = encode_audio(&chunk, AudioFormat::WavPcm16, &config.encoding).unwrap();
    let mp3 = encode_audio(&chunk, AudioFormat::Mp3, &config.encoding).unwrap();

    let wav_path = recordings.join("entry-wav.wav");
    let mp3_path = recordings.join("entry-mp3.mp3");
    fs::write(&wav_path, &wav).unwrap();
    fs::write(&mp3_path, &mp3).unwrap();
    history
        .append(entry("e-wav", "Wav entry", Some(&wav_path)))
        .unwrap();
    history
        .append(entry("e-mp3", "Mp3 entry", Some(&mp3_path)))
        .unwrap();

    assert_eq!(
        read_entry_audio_bytes(&recordings, &history, &HistoryId::new("e-wav")).unwrap(),
        wav
    );
    assert_eq!(
        read_entry_audio_bytes(&recordings, &history, &HistoryId::new("e-mp3")).unwrap(),
        mp3
    );
}
