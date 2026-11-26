use dictation_types::{HistoryEntry, HistoryId, Languages, ModeId, Transcript, TranscriptId};
use serde_json::json;

use super::super::HistoryView;

#[test]
fn history_view_distinguishes_dictation_and_translation_with_original_text() {
    let mut dictation_transcript = Transcript::new(
        TranscriptId::new("t-1"),
        "hello world",
        Languages::parse("en").unwrap(),
    )
    .with_final_text("Hello, world.")
    .with_audio_duration_ms(1);
    dictation_transcript.audio_duration_ms = 1;
    let dictation_entry = HistoryEntry::new(
        HistoryId::new("h-1"),
        dictation_transcript,
        ModeId::new("dictation"),
        2,
    );
    assert_eq!(
        serde_json::to_value(HistoryView::from(&dictation_entry)).expect("valid JSON"),
        json!({
            "id": "h-1",
            "kind": "dictation",
            "text": "Hello, world.",
            "originalText": null,
            "createdAt": 2,
            "durationMs": 1,
            "hasAudio": false,
            "inserted": true,
        })
    );

    let translation_transcript = Transcript::new(
        TranscriptId::new("t-2"),
        "Good morning",
        Languages::parse("en").unwrap(),
    )
    .with_final_text("おはようございます")
    .with_audio_duration_ms(2);
    let translation_entry = HistoryEntry::new(
        HistoryId::new("h-2"),
        translation_transcript,
        ModeId::new("translate"),
        2,
    );
    assert_eq!(
        serde_json::to_value(HistoryView::from(&translation_entry)).expect("valid JSON"),
        json!({
            "id": "h-2",
            "kind": "translate",
            "text": "おはようございます",
            "originalText": "Good morning",
            "createdAt": 2,
            "durationMs": 2,
            "hasAudio": false,
            "inserted": true,
        })
    );
}

#[test]
fn history_view_serializes_inserted_flag_for_failed_dictation_and_translation() {
    let transcript = Transcript::new(
        TranscriptId::new("t-1"),
        "Unplaced text",
        Languages::parse("en").unwrap(),
    )
    .with_final_text("Unplaced text");
    let entry = HistoryEntry::new(
        HistoryId::new("h-1"),
        transcript,
        ModeId::new("dictation"),
        1,
    )
    .with_inserted(false);
    let value = serde_json::to_value(HistoryView::from(&entry)).expect("valid JSON");
    assert_eq!(value["inserted"], json!(false));
    assert_eq!(value["text"], json!("Unplaced text"));
    assert_eq!(value["originalText"], json!(null));

    let failed_translation = HistoryEntry::new(
        HistoryId::new("h-2"),
        Transcript::new(
            TranscriptId::new("t-2"),
            "Original only",
            Languages::parse("en").unwrap(),
        )
        .with_final_text("Original only"),
        ModeId::new("translate"),
        2,
    )
    .with_inserted(false);
    let failed_view =
        serde_json::to_value(HistoryView::from(&failed_translation)).expect("valid JSON");
    assert_eq!(failed_view["kind"], json!("translate"));
    assert_eq!(failed_view["inserted"], json!(false));
    assert_eq!(failed_view["text"], json!("Original only"));
    assert_eq!(failed_view["originalText"], json!(null));
}

#[test]
fn history_view_maps_answered_and_failed_ask_entries() {
    let answered = HistoryEntry::new(
        HistoryId::new("h-ask-ok"),
        Transcript::new(
            TranscriptId::new("t-ask-ok"),
            "What is the capital of France?",
            Languages::parse("en").unwrap(),
        )
        .with_final_text("Paris."),
        ModeId::new("ask"),
        10,
    )
    .with_inserted(true);
    let answered_view = serde_json::to_value(HistoryView::from(&answered)).expect("valid JSON");
    assert_eq!(answered_view["kind"], json!("ask"));
    assert_eq!(
        answered_view["text"],
        json!("What is the capital of France?")
    );
    assert_eq!(answered_view["answer"], json!("Paris."));
    assert_eq!(answered_view["originalText"], json!(null));
    assert_eq!(answered_view["inserted"], json!(true));

    let failed = HistoryEntry::new(
        HistoryId::new("h-ask-fail"),
        Transcript::new(
            TranscriptId::new("t-ask-fail"),
            "Why is the sky blue?",
            Languages::parse("en").unwrap(),
        )
        .with_final_text("Why is the sky blue?"),
        ModeId::new("ask"),
        20,
    )
    .with_inserted(false);
    let failed_view = serde_json::to_value(HistoryView::from(&failed)).expect("valid JSON");
    assert_eq!(failed_view["kind"], json!("ask"));
    assert_eq!(failed_view["text"], json!("Why is the sky blue?"));
    assert!(failed_view.get("answer").is_none());
    assert_eq!(failed_view["inserted"], json!(false));
}

#[test]
fn history_view_exposes_lowercase_audio_extension_when_recording_exists() {
    let mp3_entry = HistoryEntry::new(
        HistoryId::new("h-mp3"),
        Transcript::new(
            TranscriptId::new("t-mp3"),
            "Recorded as MP3",
            Languages::parse("en").unwrap(),
        ),
        ModeId::new("dictation"),
        10,
    )
    .with_audio_path("/tmp/recordings/h-mp3.MP3");
    let mp3_view = serde_json::to_value(HistoryView::from(&mp3_entry)).expect("valid JSON");
    assert_eq!(mp3_view["hasAudio"], json!(true));
    assert_eq!(mp3_view["audioExtension"], json!("mp3"));

    let wav_entry = HistoryEntry::new(
        HistoryId::new("h-wav"),
        Transcript::new(
            TranscriptId::new("t-wav"),
            "Recorded as WAV",
            Languages::parse("en").unwrap(),
        ),
        ModeId::new("dictation"),
        20,
    )
    .with_audio_path("/tmp/recordings/h-wav.wav");
    let wav_view = serde_json::to_value(HistoryView::from(&wav_entry)).expect("valid JSON");
    assert_eq!(wav_view["hasAudio"], json!(true));
    assert_eq!(wav_view["audioExtension"], json!("wav"));

    let no_audio_entry = HistoryEntry::new(
        HistoryId::new("h-none"),
        Transcript::new(
            TranscriptId::new("t-none"),
            "No recording",
            Languages::parse("en").unwrap(),
        ),
        ModeId::new("dictation"),
        30,
    );
    let no_audio_view =
        serde_json::to_value(HistoryView::from(&no_audio_entry)).expect("valid JSON");
    assert_eq!(no_audio_view["hasAudio"], json!(false));
    assert!(no_audio_view.get("audioExtension").is_none());
}
