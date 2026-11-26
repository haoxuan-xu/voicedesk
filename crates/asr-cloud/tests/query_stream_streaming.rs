#[allow(dead_code)]
mod support;

use std::sync::{Arc, Mutex};

use dictation_api::AsrEngine;
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use support::{
    LocalServer, MemorySecretStore, deepgram_catalog_entry, make_engine, metadata_frame,
    push_audio_and_wait_for_partial, ramp, results_frame, streaming_options, test_config,
};
use tokio_tungstenite::accept_async;
use tokio_tungstenite::tungstenite::Message;

#[test]
fn streaming_alternates_interim_and_final_results_then_pads_silence_and_closes_stream() {
    #[derive(Default)]
    struct Recorded {
        events: Vec<String>,
        audio_bytes_before_close_stream: Vec<u8>,
    }

    let recorded = Arc::new(Mutex::new(Recorded::default()));
    let recorded_srv = Arc::clone(&recorded);

    let server = LocalServer::start(move |stream| {
        let recorded = Arc::clone(&recorded_srv);
        async move {
            let mut ws = accept_async(stream).await.expect("ws accept");
            let mut audio_frames = 0usize;

            while let Some(Ok(msg)) = ws.next().await {
                match msg {
                    Message::Binary(bytes) => {
                        assert!(!bytes.is_empty(), "empty binary frame must never be sent");
                        recorded
                            .lock()
                            .unwrap()
                            .audio_bytes_before_close_stream
                            .extend_from_slice(&bytes);
                        audio_frames += 1;
                        if audio_frames == 1 {
                            let interim = results_frame("another big", 0.0, 1.04, false, 0.85, &[]);
                            ws.send(Message::Text(interim.to_string().into()))
                                .await
                                .unwrap();
                        } else if audio_frames == 2 {
                            let final1 =
                                results_frame("another big problem", 0.0, 2.10, true, 0.96, &[]);
                            ws.send(Message::Text(final1.to_string().into()))
                                .await
                                .unwrap();
                            let interim2 = results_frame("they are", 2.10, 0.90, false, 0.82, &[]);
                            ws.send(Message::Text(interim2.to_string().into()))
                                .await
                                .unwrap();
                        }
                    }
                    Message::Text(text) => {
                        let ctrl: Value = serde_json::from_str(&text).expect("control json");
                        if ctrl["type"] == "CloseStream" {
                            recorded
                                .lock()
                                .unwrap()
                                .events
                                .push("CloseStream".to_owned());
                            let final2 =
                                results_frame("they are ready.", 2.10, 1.40, true, 0.98, &[]);
                            ws.send(Message::Text(final2.to_string().into()))
                                .await
                                .unwrap();
                            ws.send(Message::Text(metadata_frame(3.5).to_string().into()))
                                .await
                                .unwrap();
                            let _ = ws.close(None).await;
                            break;
                        }
                    }
                    Message::Close(_) => break,
                    _ => {}
                }
            }
        }
    });

    let mut config = test_config();
    config.trailing_silence_ms = 600;
    config.audio_chunk_ms = 100;

    let endpoint = server.ws_url_with_path("/v1/listen");
    let secrets = Arc::new(MemorySecretStore::with_secret(
        "deepgram.api_key",
        "dg-secret-key",
    ));
    let engine = make_engine(deepgram_catalog_entry(&endpoint), secrets, config);

    let mut session = engine
        .start(streaming_options("en"))
        .expect("start session");

    let chunk1 = ramp(1_600);
    let partial1 = push_audio_and_wait_for_partial(&mut session, &chunk1, "another big");
    assert!(partial1.is_partial);
    assert_eq!(partial1.segments.len(), 1);
    assert!(!partial1.segments[0].is_final);
    assert_eq!(partial1.segments[0].start_ms, 0);
    assert_eq!(partial1.segments[0].end_ms, 1_040);
    assert_eq!(session.push_audio(&[]).expect("no change"), None);
    assert_eq!(
        session.partial_transcript().expect("cached partial"),
        Some(partial1)
    );

    let chunk2 = ramp(1_600);
    let partial2 =
        push_audio_and_wait_for_partial(&mut session, &chunk2, "another big problem they are");
    assert!(partial2.is_partial);
    assert_eq!(partial2.segments.len(), 2);
    assert!(partial2.segments[0].is_final);
    assert_eq!(partial2.segments[0].text, "another big problem");
    assert_eq!(partial2.segments[0].start_ms, 0);
    assert_eq!(partial2.segments[0].end_ms, 2_100);
    assert!(!partial2.segments[1].is_final);
    assert_eq!(partial2.segments[1].text, "they are");
    assert_eq!(partial2.segments[1].start_ms, 2_100);
    assert_eq!(partial2.segments[1].end_ms, 3_000);

    let final_transcript = session.finish().expect("finish session");
    assert!(!final_transcript.is_partial);
    assert_eq!(
        final_transcript.raw_text,
        "another big problem they are ready."
    );
    assert_eq!(final_transcript.segments.len(), 2);
    assert!(final_transcript.segments.iter().all(|s| s.is_final));
    assert_eq!(final_transcript.segments[0].text, "another big problem");
    assert_eq!(final_transcript.segments[1].text, "they are ready.");
    assert_eq!(final_transcript.segments[1].start_ms, 2_100);
    assert_eq!(final_transcript.segments[1].end_ms, 3_500);
    assert_eq!(final_transcript.audio_duration_ms, 200);
    assert_eq!(final_transcript.request_routes.len(), 1);
    assert_eq!(
        final_transcript.request_routes[0].endpoint.as_deref(),
        Some(endpoint.as_str())
    );

    let rec = recorded.lock().unwrap();
    assert_eq!(rec.events, vec!["CloseStream"]);

    let expected_user_bytes = 3_200 * 2;
    let expected_silence_bytes = 9_600 * 2;
    assert_eq!(
        rec.audio_bytes_before_close_stream.len(),
        expected_user_bytes + expected_silence_bytes
    );
    assert!(
        rec.audio_bytes_before_close_stream[expected_user_bytes..]
            .iter()
            .all(|&b| b == 0)
    );

    assert!(session.push_audio(&chunk1).is_err());
    assert!(session.finish().is_err());
    session.cancel().expect("cancel after finish is idempotent");
}
