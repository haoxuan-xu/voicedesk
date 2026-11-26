use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use audio::{EncodingTuning, encode_audio};
use dictation_api::HistoryStore;
use dictation_types::{
    AudioChunk, AudioFormat, HistoryEntry, HistoryId, Languages, ModeId, StageTimings, Transcript,
    TranscriptId,
};
use runtime::RetranscribeResult;
use storage::HistoryFile;

use super::retranscribe_entry_with;

fn temp_dir(name: &str) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(1);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "voicedeck-retranscribe-desktop-{}-{name}-{n}",
        std::process::id()
    ));
    let _ = fs::create_dir_all(&dir);
    dir
}

#[test]
fn retranscribe_entry_updates_failed_audio_only_entry_in_place_and_clears_failed_reason() {
    let dir = temp_dir("update-failed");
    let recordings_dir = dir.join("recordings");
    fs::create_dir_all(&recordings_dir).unwrap();
    let history = HistoryFile::open(&dir.join("history.db")).unwrap();

    let chunk = AudioChunk::new(vec![0.1_f32; 1600], 16_000, 1);
    let wav_bytes = encode_audio(
        &chunk,
        AudioFormat::WavPcm16,
        &EncodingTuning {
            mp3_bitrate_kbps: 64,
        },
    )
    .unwrap();
    let wav_path = recordings_dir.join("entry-1.wav");
    fs::write(&wav_path, wav_bytes).unwrap();

    let mut transcript = Transcript::new(
        TranscriptId::new("dictation-1"),
        String::new(),
        Languages::parse("en").unwrap(),
    );
    transcript.audio_duration_ms = 100;
    let entry = HistoryEntry::new(
        HistoryId::new("entry-1"),
        transcript,
        ModeId::new("dictation"),
        1_700_000_000_000,
    )
    .with_inserted(false)
    .with_primary_failure_kind("asr_engine")
    .with_audio_path(wav_path.to_str().unwrap());
    history.append(entry).unwrap();

    let before =
        super::HistoryView::from(&history.get(&HistoryId::new("entry-1")).unwrap().unwrap());
    assert_eq!(before.failed_reason.as_deref(), Some("asr_engine"));
    assert_eq!(before.text, "");

    let updated = retranscribe_entry_with(&recordings_dir, &history, "entry-1", |decoded, mode| {
        assert_eq!(decoded.sample_rate_hz, 16_000);
        assert_eq!(mode, None);
        Ok(RetranscribeResult {
            raw_text: "Hello recovered world.".to_owned(),
            final_text: "Hello recovered world.".to_owned(),
            languages: Languages::parse("en").unwrap(),
            engine: Some("sherpa-onnx".to_owned()),
            model: Some("qwen3-asr-0.6b-int8".to_owned()),
            used_fallback: Some(false),
            primary_failure_kind: None,
            skipped_fallbacks: Vec::new(),
            timings: StageTimings::default(),
        })
    })
    .unwrap();

    assert_eq!(updated.id, "entry-1");
    assert_eq!(updated.text, "Hello recovered world.");
    assert_eq!(updated.failed_reason, None);
    assert!(updated.has_audio);
    assert_eq!(updated.duration_ms, 100);

    let persisted = history.get(&HistoryId::new("entry-1")).unwrap().unwrap();
    assert_eq!(
        persisted.transcript.effective_text(),
        "Hello recovered world."
    );
    assert_eq!(persisted.primary_failure_kind, None);
    assert_eq!(persisted.audio_path.as_deref(), wav_path.to_str());

    let err = retranscribe_entry_with(&recordings_dir, &history, "entry-1", |_, _| {
        history.delete(&HistoryId::new("entry-1")).unwrap();
        Ok(RetranscribeResult {
            raw_text: "Ghost".to_owned(),
            final_text: "Ghost".to_owned(),
            languages: Languages::parse("en").unwrap(),
            engine: None,
            model: None,
            used_fallback: Some(false),
            primary_failure_kind: None,
            skipped_fallbacks: Vec::new(),
            timings: StageTimings::default(),
        })
    })
    .unwrap_err();
    assert_eq!(err.kind, dictation_types::ErrorKind::NotFound);
    assert!(history.get(&HistoryId::new("entry-1")).unwrap().is_none());

    let _ = fs::remove_dir_all(&dir);
}
