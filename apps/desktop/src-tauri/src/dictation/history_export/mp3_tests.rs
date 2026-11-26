use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use audio::{AudioConfig, encode_audio};
use dictation_api::HistoryStore;
use dictation_types::{
    AudioChunk, AudioFormat, HistoryEntry, HistoryId, Languages, ModeId, Transcript, TranscriptId,
};
use storage::HistoryFile;
use zip::ZipArchive;

use super::{
    ArchiveEntryRequest, prepare_history_archive, prepare_recording_export, write_history_archive,
    write_recording_export,
};

struct TempFolder(PathBuf);

impl TempFolder {
    fn new(label: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "voicedeck-history-export-mp3-{label}-{}-{}",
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

fn entry(id: &str, text: &str, created_at_ms: u64, audio_path: Option<&Path>) -> HistoryEntry {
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

fn tone_chunk() -> AudioChunk {
    let samples: Vec<f32> = (0..8_000)
        .map(|i| 0.4 * (2.0 * std::f32::consts::PI * 440.0 * i as f32 / 16_000.0).sin())
        .collect();
    AudioChunk::new(samples, 16_000, 1)
}

#[test]
fn exporting_mp3_and_wav_recordings_copies_original_bytes_without_reencoding() {
    let dir = TempFolder::new("single-copy");
    let recordings = dir.join("recordings");
    let exports = dir.join("exports");
    fs::create_dir_all(&recordings).unwrap();
    fs::create_dir_all(&exports).unwrap();
    let history = HistoryFile::open(&dir.join("history.db")).unwrap();

    let config = AudioConfig::bundled().unwrap();
    let chunk = tone_chunk();
    let wav_bytes = encode_audio(&chunk, AudioFormat::WavPcm16, &config.encoding).unwrap();
    let mp3_bytes = encode_audio(&chunk, AudioFormat::Mp3, &config.encoding).unwrap();

    let wav_source = recordings.join("legacy.wav");
    let mp3_source = recordings.join("newer.mp3");
    fs::write(&wav_source, &wav_bytes).unwrap();
    fs::write(&mp3_source, &mp3_bytes).unwrap();

    history
        .append(entry(
            "h-wav",
            "Legacy wav entry",
            1_777_644_300_000,
            Some(&wav_source),
        ))
        .unwrap();
    history
        .append(entry(
            "h-mp3",
            "Newer mp3 entry",
            1_777_644_310_000,
            Some(&mp3_source),
        ))
        .unwrap();

    let prepared_mp3 = prepare_recording_export(
        &recordings,
        &history,
        &HistoryId::new("h-mp3"),
        "voicedeck-20260501-140510",
    )
    .unwrap();
    assert_eq!(prepared_mp3.extension.as_deref(), Some("mp3"));
    assert_eq!(prepared_mp3.suggested_name, "voicedeck-20260501-140510.mp3");
    let written_mp3 = write_recording_export(&prepared_mp3, exports.join("exported-mp3")).unwrap();
    assert_eq!(written_mp3, exports.join("exported-mp3.mp3"));
    assert_eq!(fs::read(&written_mp3).unwrap(), mp3_bytes);

    let prepared_wav = prepare_recording_export(
        &recordings,
        &history,
        &HistoryId::new("h-wav"),
        "voicedeck-20260501-140500",
    )
    .unwrap();
    assert_eq!(prepared_wav.extension.as_deref(), Some("wav"));
    assert_eq!(prepared_wav.suggested_name, "voicedeck-20260501-140500.wav");
    let written_wav = write_recording_export(&prepared_wav, exports.join("exported-wav")).unwrap();
    assert_eq!(written_wav, exports.join("exported-wav.wav"));
    assert_eq!(fs::read(&written_wav).unwrap(), wav_bytes);
}

#[test]
fn batch_archive_preserves_mixed_wav_and_mp3_recordings_verbatim() {
    let dir = TempFolder::new("mixed-zip");
    let recordings = dir.join("recordings");
    let exports = dir.join("exports");
    fs::create_dir_all(&recordings).unwrap();
    fs::create_dir_all(&exports).unwrap();
    let history = HistoryFile::open(&dir.join("history.db")).unwrap();

    let config = AudioConfig::bundled().unwrap();
    let chunk = tone_chunk();
    let wav_bytes = encode_audio(&chunk, AudioFormat::WavPcm16, &config.encoding).unwrap();
    let mp3_bytes = encode_audio(&chunk, AudioFormat::Mp3, &config.encoding).unwrap();

    let wav_source = recordings.join("legacy.wav");
    let mp3_source = recordings.join("newer.mp3");
    fs::write(&wav_source, &wav_bytes).unwrap();
    fs::write(&mp3_source, &mp3_bytes).unwrap();

    history
        .append(entry(
            "h-wav",
            "First wav",
            1_777_644_300_000,
            Some(&wav_source),
        ))
        .unwrap();
    history
        .append(entry(
            "h-mp3",
            "Second mp3",
            1_777_644_310_000,
            Some(&mp3_source),
        ))
        .unwrap();

    let prepared = prepare_history_archive(
        &recordings,
        &history,
        &[
            ArchiveEntryRequest {
                id: "h-wav".to_owned(),
                timestamp: "20260501-140500".to_owned(),
            },
            ArchiveEntryRequest {
                id: "h-mp3".to_owned(),
                timestamp: "20260501-140510".to_owned(),
            },
        ],
        "Original: {text}",
    )
    .unwrap();
    let zip_path = write_history_archive(&prepared, exports.join("mixed.zip")).unwrap();

    let mut archive = ZipArchive::new(File::open(&zip_path).unwrap()).unwrap();
    let mut archived_wav = Vec::new();
    archive
        .by_name("voicedeck-20260501-140500.wav")
        .unwrap()
        .read_to_end(&mut archived_wav)
        .unwrap();
    assert_eq!(archived_wav, wav_bytes);

    let mut archived_mp3 = Vec::new();
    archive
        .by_name("voicedeck-20260501-140510.mp3")
        .unwrap()
        .read_to_end(&mut archived_mp3)
        .unwrap();
    assert_eq!(archived_mp3, mp3_bytes);
}
