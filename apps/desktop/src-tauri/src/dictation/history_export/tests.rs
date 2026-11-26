use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use audio::{AudioConfig, encode_audio};
use dictation_api::HistoryStore;
use dictation_types::{
    AudioChunk, AudioFormat, ErrorKind, HistoryEntry, HistoryId, Languages, ModeId, Transcript,
    TranscriptId,
};
use storage::HistoryFile;
use zip::{DateTime, ZipArchive};

use super::*;

struct TempFolder(PathBuf);

impl TempFolder {
    fn new(label: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "voicedeck-history-export-{label}-{}-{}",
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

fn sample_wav_bytes(samples: &[f32]) -> Vec<u8> {
    let config = AudioConfig::bundled().unwrap();
    let chunk = AudioChunk::new(samples.to_vec(), 16_000, 1);
    encode_audio(&chunk, AudioFormat::WavPcm16, &config.encoding).unwrap()
}

fn assert_valid_wav_pcm16_mono_16khz(bytes: &[u8]) {
    assert!(bytes.len() >= 44, "WAV file shorter than 44-byte header");
    assert_eq!(&bytes[0..4], b"RIFF");
    let riff_size = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
    assert_eq!(riff_size + 8, bytes.len());
    assert_eq!(&bytes[8..12], b"WAVE");
    assert_eq!(&bytes[12..16], b"fmt ");
    let fmt_size = u32::from_le_bytes(bytes[16..20].try_into().unwrap());
    assert_eq!(fmt_size, 16);
    let audio_format = u16::from_le_bytes(bytes[20..22].try_into().unwrap());
    assert_eq!(audio_format, 1, "expected PCM format");
    let channels = u16::from_le_bytes(bytes[22..24].try_into().unwrap());
    assert_eq!(channels, 1, "expected mono audio");
    let sample_rate = u32::from_le_bytes(bytes[24..28].try_into().unwrap());
    assert_eq!(sample_rate, 16_000, "expected 16 kHz sample rate");
    let bits_per_sample = u16::from_le_bytes(bytes[34..36].try_into().unwrap());
    assert_eq!(bits_per_sample, 16, "expected 16-bit samples");
    assert_eq!(&bytes[36..40], b"data");
    let data_size = u32::from_le_bytes(bytes[40..44].try_into().unwrap()) as usize;
    assert_eq!(data_size, bytes.len() - 44);
    assert!(data_size > 0);
}

fn dictation_entry(
    id: &str,
    text: &str,
    created_at_ms: u64,
    audio_path: Option<&Path>,
) -> HistoryEntry {
    let mut transcript = Transcript::new(
        TranscriptId::new(format!("t-{id}")),
        text,
        Languages::parse("en").unwrap(),
    );
    transcript.final_text = Some(text.to_owned());
    let base = HistoryEntry::new(
        HistoryId::new(id),
        transcript,
        ModeId::new("dictation"),
        created_at_ms,
    );
    match audio_path {
        Some(path) => base.with_audio_path(path.to_string_lossy()),
        None => base,
    }
}

fn translate_entry(
    id: &str,
    raw_text: &str,
    translated_text: &str,
    created_at_ms: u64,
    audio_path: Option<&Path>,
) -> HistoryEntry {
    let mut transcript = Transcript::new(
        TranscriptId::new(format!("t-{id}")),
        raw_text,
        Languages::parse("ja").unwrap(),
    );
    transcript.final_text = Some(translated_text.to_owned());
    let base = HistoryEntry::new(
        HistoryId::new(id),
        transcript,
        ModeId::new(TRANSLATE_MODE_ID),
        created_at_ms,
    );
    match audio_path {
        Some(path) => base.with_audio_path(path.to_string_lossy()),
        None => base,
    }
}

#[test]
fn single_recording_export_writes_valid_wav_and_restores_deleted_extension() {
    let folder = TempFolder::new("single-audio");
    let recordings = folder.join("recordings");
    let exports = folder.join("exports");
    fs::create_dir_all(&recordings).unwrap();
    fs::create_dir_all(&exports).unwrap();
    let history = HistoryFile::open(&folder.join("history.db")).unwrap();

    let wav = sample_wav_bytes(&[0.0, 0.5, -0.5, 0.25, -0.25, 0.0]);
    let source = recordings.join("clip-1.wav");
    fs::write(&source, &wav).unwrap();
    history
        .append(dictation_entry("clip-1", "Hello", 1_000, Some(&source)))
        .unwrap();

    let prepared = prepare_recording_export(
        &recordings,
        &history,
        &HistoryId::new("clip-1"),
        "voicedeck-20260501-120000",
    )
    .unwrap();
    assert_eq!(prepared.suggested_name, "voicedeck-20260501-120000.wav");
    assert_eq!(prepared.extension.as_deref(), Some("wav"));

    let exact =
        write_recording_export(&prepared, exports.join("voicedeck-20260501-120000.wav")).unwrap();
    assert_eq!(exact, exports.join("voicedeck-20260501-120000.wav"));
    let exact_bytes = fs::read(&exact).unwrap();
    assert_eq!(exact_bytes, wav);
    assert_valid_wav_pcm16_mono_16khz(&exact_bytes);

    let restored = write_recording_export(&prepared, exports.join("renamed-without-ext")).unwrap();
    assert_eq!(restored, exports.join("renamed-without-ext.wav"));
    assert!(!exports.join("renamed-without-ext").exists());
    let restored_bytes = fs::read(&restored).unwrap();
    assert_eq!(restored_bytes, wav);
    assert_valid_wav_pcm16_mono_16khz(&restored_bytes);

    let versioned = write_recording_export(&prepared, exports.join("take.v1")).unwrap();
    assert_eq!(versioned, exports.join("take.v1.wav"));
    assert_eq!(fs::read(&versioned).unwrap(), wav);
}

#[test]
fn single_text_export_writes_utf8_and_restores_deleted_extension() {
    let folder = TempFolder::new("single-text");
    let exports = folder.join("exports");
    fs::create_dir_all(&exports).unwrap();

    let content = "Meet at noon.\nOriginal: caf\u{00e9} \u{2014} \u{4e2d}\u{6587}.\n";

    let explicit =
        export_single_text(content, exports.join("voicedeck-20260501-120000.txt")).unwrap();
    assert_eq!(explicit, exports.join("voicedeck-20260501-120000.txt"));
    assert_eq!(fs::read_to_string(&explicit).unwrap(), content);

    let restored = export_single_text(content, exports.join("plain-notes")).unwrap();
    assert_eq!(restored, exports.join("plain-notes.txt"));
    assert!(!exports.join("plain-notes").exists());
    assert_eq!(fs::read_to_string(&restored).unwrap(), content);

    let empty_target = exports.join("should-not-exist");
    let err = export_single_text("", empty_target.clone()).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Validation);
    assert!(!empty_target.exists());
    assert!(!exports.join("should-not-exist.txt").exists());
}

#[test]
fn batch_archive_export_writes_valid_zip_with_paired_files_translations_and_deduped_timestamps() {
    let folder = TempFolder::new("batch-zip");
    let recordings = folder.join("recordings");
    let exports = folder.join("exports");
    fs::create_dir_all(&recordings).unwrap();
    fs::create_dir_all(&exports).unwrap();
    let history = HistoryFile::open(&folder.join("history.db")).unwrap();

    let wav_first = sample_wav_bytes(&[0.0, 0.8, -0.8, 0.0]);
    let wav_second = sample_wav_bytes(&[0.1, -0.1, 0.4, -0.4, 0.2, -0.2]);
    let wav_later = sample_wav_bytes(&[0.0, 0.25, 0.5, 0.25, 0.0]);

    let audio_first = recordings.join("e-1.wav");
    let audio_second = recordings.join("e-2.wav");
    let audio_later = recordings.join("e-4.wav");
    fs::write(&audio_first, &wav_first).unwrap();
    fs::write(&audio_second, &wav_second).unwrap();
    fs::write(&audio_later, &wav_later).unwrap();

    history
        .append(dictation_entry(
            "e-1",
            "First dictation line.",
            1_777_644_309_100,
            Some(&audio_first),
        ))
        .unwrap();
    history
        .append(translate_entry(
            "e-2",
            "Rendez-vous \u{00e0} midi.",
            "Meet at noon.",
            1_777_644_309_400,
            Some(&audio_second),
        ))
        .unwrap();
    history
        .append(dictation_entry(
            "e-3",
            "Third entry without audio.",
            1_777_644_309_900,
            None,
        ))
        .unwrap();
    history
        .append(dictation_entry(
            "e-4",
            "Later entry with UTF-8: \u{4e2d}\u{6587} caf\u{00e9}.",
            1_777_644_310_000,
            Some(&audio_later),
        ))
        .unwrap();

    let items = vec![
        ArchiveEntryRequest {
            id: "e-4".to_owned(),
            timestamp: "20260501-140510".to_owned(),
        },
        ArchiveEntryRequest {
            id: "e-2".to_owned(),
            timestamp: "20260501-140509".to_owned(),
        },
        ArchiveEntryRequest {
            id: "e-1".to_owned(),
            timestamp: "20260501-140509".to_owned(),
        },
        ArchiveEntryRequest {
            id: "e-3".to_owned(),
            timestamp: "20260501-140509".to_owned(),
        },
        ArchiveEntryRequest {
            id: "e-2".to_owned(),
            timestamp: "20260501-140509".to_owned(),
        },
    ];

    let prepared =
        prepare_history_archive(&recordings, &history, &items, "Original: {text}").unwrap();
    let written =
        write_history_archive(&prepared, exports.join("voicedeck-history-batch")).unwrap();
    assert_eq!(written, exports.join("voicedeck-history-batch.zip"));
    assert!(!exports.join("voicedeck-history-batch").exists());
    assert!(written.is_file());

    let file = File::open(&written).unwrap();
    let mut archive = ZipArchive::new(file).unwrap();
    assert_eq!(archive.len(), 7, "expected 4 text files + 3 wav files");

    let mut extracted: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut timestamps: BTreeMap<String, DateTime> = BTreeMap::new();
    for idx in 0..archive.len() {
        let mut entry = archive.by_index(idx).unwrap();
        let name = entry.name().unwrap().into_owned();
        let modified = entry.last_modified().expect("zip entry must have mtime");
        let mut buf = Vec::new();
        entry.read_to_end(&mut buf).unwrap();
        assert!(
            extracted.insert(name.clone(), buf).is_none(),
            "duplicate zip entry name: {name}"
        );
        timestamps.insert(name, modified);
    }

    let expected_names: Vec<&str> = vec![
        "voicedeck-20260501-140509-2.txt",
        "voicedeck-20260501-140509-2.wav",
        "voicedeck-20260501-140509-3.txt",
        "voicedeck-20260501-140509.txt",
        "voicedeck-20260501-140509.wav",
        "voicedeck-20260501-140510.txt",
        "voicedeck-20260501-140510.wav",
    ];
    let actual_names: Vec<&str> = extracted.keys().map(String::as_str).collect();
    assert_eq!(actual_names, expected_names);

    let expected_first = DateTime::from_date_and_time(2026, 5, 1, 14, 5, 8).unwrap();
    let expected_later = DateTime::from_date_and_time(2026, 5, 1, 14, 5, 10).unwrap();
    for name in [
        "voicedeck-20260501-140509.txt",
        "voicedeck-20260501-140509.wav",
        "voicedeck-20260501-140509-2.txt",
        "voicedeck-20260501-140509-2.wav",
        "voicedeck-20260501-140509-3.txt",
    ] {
        assert_eq!(
            timestamps[name], expected_first,
            "unexpected mtime for {name}"
        );
    }
    for name in [
        "voicedeck-20260501-140510.txt",
        "voicedeck-20260501-140510.wav",
    ] {
        assert_eq!(
            timestamps[name], expected_later,
            "unexpected mtime for {name}"
        );
    }

    assert_eq!(
        String::from_utf8(extracted["voicedeck-20260501-140509.txt"].clone()).unwrap(),
        "First dictation line.\n"
    );
    assert_eq!(
        String::from_utf8(extracted["voicedeck-20260501-140509-2.txt"].clone()).unwrap(),
        "Meet at noon.\nOriginal: Rendez-vous \u{00e0} midi.\n"
    );
    assert_eq!(
        String::from_utf8(extracted["voicedeck-20260501-140509-3.txt"].clone()).unwrap(),
        "Third entry without audio.\n"
    );
    assert_eq!(
        String::from_utf8(extracted["voicedeck-20260501-140510.txt"].clone()).unwrap(),
        "Later entry with UTF-8: \u{4e2d}\u{6587} caf\u{00e9}.\n"
    );

    for (name, expected_bytes) in [
        ("voicedeck-20260501-140509.wav", &wav_first),
        ("voicedeck-20260501-140509-2.wav", &wav_second),
        ("voicedeck-20260501-140510.wav", &wav_later),
    ] {
        let bytes = &extracted[name];
        assert_eq!(bytes, expected_bytes, "audio mismatch for {name}");
        assert_valid_wav_pcm16_mono_16khz(bytes);
    }
}

#[test]
fn batch_archive_rejects_recording_escape_sanitizes_timestamps_and_skips_missing_audio() {
    let folder = TempFolder::new("batch-safety");
    let recordings = folder.join("recordings");
    let exports = folder.join("exports");
    fs::create_dir_all(&recordings).unwrap();
    fs::create_dir_all(&exports).unwrap();
    let history = HistoryFile::open(&folder.join("history.db")).unwrap();

    let err = prepare_history_archive(&recordings, &history, &[], "").unwrap_err();
    assert_eq!(err.kind, ErrorKind::Validation);

    let outside = folder.join("secret.wav");
    fs::write(&outside, b"not-allowed").unwrap();
    history
        .append(dictation_entry("escape", "Secret", 1_000, Some(&outside)))
        .unwrap();
    let err = prepare_history_archive(
        &recordings,
        &history,
        &[ArchiveEntryRequest {
            id: "escape".to_owned(),
            timestamp: "20260501-120000".to_owned(),
        }],
        "Original: {text}",
    )
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Validation);

    let missing_wav = recordings.join("deleted.wav");
    history
        .append(dictation_entry(
            "safe",
            "Kept text.",
            1_777_644_310_000,
            Some(&missing_wav),
        ))
        .unwrap();
    let prepared = prepare_history_archive(
        &recordings,
        &history,
        &[ArchiveEntryRequest {
            id: "safe".to_owned(),
            timestamp: "../../evil/path".to_owned(),
        }],
        "Original: {text}",
    )
    .unwrap();
    let written = write_history_archive(&prepared, exports.join("sanitized.zip")).unwrap();

    let mut archive = ZipArchive::new(File::open(&written).unwrap()).unwrap();
    assert_eq!(archive.len(), 1);
    let mut entry = archive.by_index(0).unwrap();
    let entry_name = entry.name().unwrap().into_owned();
    assert!(
        !entry_name.contains('/') && !entry_name.contains('\\') && !entry_name.contains(".."),
        "zip entry name must be flat and safe, got {entry_name}"
    );
    assert!(entry_name.ends_with(".txt"));
    assert_eq!(entry.last_modified(), Some(DateTime::default()));
    let mut text = String::new();
    entry.read_to_string(&mut text).unwrap();
    assert_eq!(text, "Kept text.\n");
}

#[test]
fn archive_text_formatter_includes_question_and_answer_for_ask_entries() {
    let answered = HistoryEntry::new(
        HistoryId::new("ask-ok"),
        Transcript::new(
            TranscriptId::new("t-ask-ok"),
            "How tall is Mount Everest?",
            Languages::parse("en").unwrap(),
        )
        .with_final_text("8,848.86 meters."),
        ModeId::new("ask"),
        1_777_644_310_000,
    )
    .with_inserted(true);
    assert_eq!(
        format_entry_text_for_archive(&answered, "Original: {text}"),
        "How tall is Mount Everest?\n\n8,848.86 meters.\n"
    );

    let failed = HistoryEntry::new(
        HistoryId::new("ask-fail"),
        Transcript::new(
            TranscriptId::new("t-ask-fail"),
            "Unanswered question?",
            Languages::parse("en").unwrap(),
        )
        .with_final_text("Unanswered question?"),
        ModeId::new("ask"),
        1_777_644_310_000,
    )
    .with_inserted(false);
    assert_eq!(
        format_entry_text_for_archive(&failed, "Original: {text}"),
        "Unanswered question?\n"
    );
}
