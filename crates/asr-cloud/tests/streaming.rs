#[allow(dead_code)]
mod support;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use dictation_api::AsrEngine;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use support::{
    LocalServer, MemorySecretStore, make_engine, options, push_audio_and_wait_for_partial, ramp,
    sample_catalog_entry, streaming_options, test_config, with_setting,
};
use tokio_tungstenite::accept_async;
use tokio_tungstenite::tungstenite::Message;

#[test]
fn streaming_alternates_provisional_and_confirmed_tokens_then_pads_silence_and_finalizes() {
    #[derive(Default)]
    struct Recorded {
        events: Vec<String>,
        audio_bytes_before_finalize: Vec<u8>,
        audio_bytes_after_finalize: Vec<u8>,
    }

    let recorded = Arc::new(Mutex::new(Recorded::default()));
    let recorded_srv = Arc::clone(&recorded);

    let server = LocalServer::start(move |stream| {
        let recorded = Arc::clone(&recorded_srv);
        async move {
            let mut ws = accept_async(stream).await.expect("ws accept");
            let first = ws.next().await.expect("start frame").expect("ok");
            assert!(first.is_text());
            recorded.lock().unwrap().events.push("start".to_owned());

            let mut audio_frames = 0usize;
            let mut saw_finalize = false;

            while let Some(Ok(msg)) = ws.next().await {
                match msg {
                    Message::Binary(bytes) => {
                        {
                            let mut rec = recorded.lock().unwrap();
                            if saw_finalize {
                                rec.audio_bytes_after_finalize.extend_from_slice(&bytes);
                            } else {
                                rec.audio_bytes_before_finalize.extend_from_slice(&bytes);
                            }
                        }

                        audio_frames += 1;
                        if audio_frames == 1 {
                            let reply = json!({
                                "tokens": [
                                    {"text": "How", "start_ms": 0, "end_ms": 180, "confidence": 0.80, "is_final": false},
                                    {"text": "'re", "start_ms": 180, "end_ms": 300, "confidence": 0.70, "is_final": false}
                                ],
                                "final_audio_proc_ms": 0,
                                "total_audio_proc_ms": 300
                            });
                            ws.send(Message::Text(reply.to_string().into()))
                                .await
                                .unwrap();
                        } else if audio_frames == 2 {
                            let reply = json!({
                                "tokens": [
                                    {"text": "How", "start_ms": 0, "end_ms": 180, "confidence": 0.96, "is_final": true},
                                    {"text": " ", "start_ms": 180, "end_ms": 190, "confidence": 0.99, "is_final": true},
                                    {"text": "are", "start_ms": 190, "end_ms": 350, "confidence": 0.88, "is_final": false},
                                    {"text": " ", "start_ms": 350, "end_ms": 360, "confidence": 0.90, "is_final": false},
                                    {"text": "you", "start_ms": 360, "end_ms": 500, "confidence": 0.84, "is_final": false}
                                ],
                                "final_audio_proc_ms": 190,
                                "total_audio_proc_ms": 500
                            });
                            ws.send(Message::Text(reply.to_string().into()))
                                .await
                                .unwrap();
                        }
                    }
                    Message::Text(text) => {
                        if text.is_empty() {
                            recorded
                                .lock()
                                .unwrap()
                                .events
                                .push("end_of_stream".to_owned());
                            let done = json!({
                                "tokens": [],
                                "final_audio_proc_ms": 1200,
                                "total_audio_proc_ms": 1200,
                                "finished": true
                            });
                            ws.send(Message::Text(done.to_string().into()))
                                .await
                                .unwrap();
                            let _ = ws.close(None).await;
                            break;
                        }
                        let ctrl: Value = serde_json::from_str(&text).expect("control json");
                        if ctrl["type"] == "finalize" {
                            saw_finalize = true;
                            recorded.lock().unwrap().events.push("finalize".to_owned());
                            let reply = json!({
                                "tokens": [
                                    {"text": "are", "start_ms": 190, "end_ms": 350, "confidence": 0.95, "is_final": true},
                                    {"text": " ", "start_ms": 350, "end_ms": 360, "confidence": 0.99, "is_final": true},
                                    {"text": "you", "start_ms": 360, "end_ms": 500, "confidence": 0.97, "is_final": true},
                                    {"text": " ", "start_ms": 500, "end_ms": 510, "confidence": 0.99, "is_final": true},
                                    {"text": "do", "start_ms": 510, "end_ms": 620, "confidence": 0.93, "is_final": true},
                                    {"text": "ing", "start_ms": 620, "end_ms": 740, "confidence": 0.94, "is_final": true},
                                    {"text": "?", "start_ms": 740, "end_ms": 760, "confidence": 0.98, "is_final": true},
                                    {"text": "<fin>", "is_final": true}
                                ],
                                "final_audio_proc_ms": 1200,
                                "total_audio_proc_ms": 1200
                            });
                            ws.send(Message::Text(reply.to_string().into()))
                                .await
                                .unwrap();
                        }
                    }
                    Message::Close(_) => break,
                    _ => {}
                }
            }
        }
    });

    let mut config = test_config();
    config.trailing_silence_ms = 1_200;
    config.audio_chunk_ms = 100;

    let endpoint = server.ws_url();
    let secrets = Arc::new(MemorySecretStore::with_secret(
        "soniox.api_key",
        "sk-test-123",
    ));
    let engine = make_engine(sample_catalog_entry(&endpoint), secrets, config);

    let mut session = engine
        .start(streaming_options("en"))
        .expect("start session");

    let chunk1 = ramp(1_600);
    let partial1 = push_audio_and_wait_for_partial(&mut session, &chunk1, "How're");
    assert!(partial1.is_partial);
    assert_eq!(partial1.segments.len(), 1);
    assert!(!partial1.segments[0].is_final);
    assert_eq!(partial1.segments[0].text, "How're");
    assert_eq!(session.push_audio(&[]).expect("no new partial"), None);
    assert_eq!(
        session.partial_transcript().expect("cached partial"),
        Some(partial1)
    );

    let chunk2 = ramp(1_600);
    let partial2 = push_audio_and_wait_for_partial(&mut session, &chunk2, "How are you");
    assert!(partial2.is_partial);
    assert_eq!(partial2.segments.len(), 2);
    assert!(partial2.segments[0].is_final);
    assert_eq!(partial2.segments[0].text, "How ");
    assert!(!partial2.segments[1].is_final);
    assert_eq!(partial2.segments[1].text, "are you");

    let final_transcript = session.finish().expect("finish session");
    assert!(!final_transcript.is_partial);
    assert_eq!(final_transcript.raw_text, "How are you doing?");
    assert_eq!(final_transcript.segments.len(), 1);
    assert!(final_transcript.segments[0].is_final);
    assert_eq!(final_transcript.segments[0].text, "How are you doing?");
    assert_eq!(final_transcript.segments[0].start_ms, 0);
    assert_eq!(final_transcript.segments[0].end_ms, 760);
    assert_eq!(final_transcript.audio_duration_ms, 200);
    assert_eq!(final_transcript.request_routes.len(), 1);
    assert_eq!(
        final_transcript.request_routes[0].endpoint.as_deref(),
        Some(endpoint.as_str())
    );
    assert_eq!(final_transcript.request_routes[0].provider_id, engine.id());

    let rec = recorded.lock().unwrap();
    assert_eq!(rec.events, vec!["start", "finalize", "end_of_stream"]);
    assert!(rec.audio_bytes_after_finalize.is_empty());

    let expected_user_bytes = 3_200 * 2;
    let expected_silence_bytes = 19_200 * 2;
    assert_eq!(
        rec.audio_bytes_before_finalize.len(),
        expected_user_bytes + expected_silence_bytes
    );
    let silence_tail = &rec.audio_bytes_before_finalize[expected_user_bytes..];
    assert!(
        silence_tail.iter().all(|&b| b == 0),
        "trailing silence bytes before finalize must all be zero"
    );

    assert!(session.push_audio(&chunk1).is_err());
    assert!(session.finish().is_err());
    session.cancel().expect("cancel after finish is idempotent");
}

#[test]
fn transcribe_chunks_large_audio_and_encodes_configured_pcm_format() {
    let received_format = Arc::new(Mutex::new(String::new()));
    let received_bytes = Arc::new(Mutex::new(Vec::<u8>::new()));
    let frame_counts = Arc::new(Mutex::new(0usize));

    let fmt_srv = Arc::clone(&received_format);
    let bytes_srv = Arc::clone(&received_bytes);
    let frames_srv = Arc::clone(&frame_counts);

    let server = LocalServer::start(move |stream| {
        let fmt_srv = Arc::clone(&fmt_srv);
        let bytes_srv = Arc::clone(&bytes_srv);
        let frames_srv = Arc::clone(&frames_srv);
        async move {
            let mut ws = accept_async(stream).await.unwrap();
            let start = ws.next().await.unwrap().unwrap();
            let parsed: Value = serde_json::from_str(start.to_text().unwrap()).unwrap();
            *fmt_srv.lock().unwrap() = parsed["audio_format"].as_str().unwrap().to_owned();

            while let Some(Ok(msg)) = ws.next().await {
                match msg {
                    Message::Binary(data) => {
                        *frames_srv.lock().unwrap() += 1;
                        bytes_srv.lock().unwrap().extend_from_slice(&data);
                    }
                    Message::Text(text) if text.is_empty() => {
                        ws.send(Message::Text(
                            json!({"tokens": [], "finished": true}).to_string().into(),
                        ))
                        .await
                        .unwrap();
                        break;
                    }
                    Message::Text(text) => {
                        let ctrl: Value = serde_json::from_str(&text).unwrap();
                        if ctrl["type"] == "finalize" {
                            ws.send(Message::Text(
                                json!({
                                    "tokens": [
                                        {"text": "Hello", "is_final": true},
                                        {"text": "<end>", "is_final": true},
                                        {"text": " world", "is_final": true},
                                        {"text": "<fin>", "is_final": true}
                                    ]
                                })
                                .to_string()
                                .into(),
                            ))
                            .await
                            .unwrap();
                        }
                    }
                    _ => {}
                }
            }
        }
    });

    let mut config = test_config();
    config.trailing_silence_ms = 0;
    config.audio_chunk_ms = 50; // 800 samples per frame at 16 kHz.

    let model = with_setting(
        sample_catalog_entry(&server.ws_url()),
        "audioFormat",
        Some("pcm_f32le"),
    );
    let secrets = Arc::new(MemorySecretStore::with_secret("soniox.api_key", "sk-f32"));
    let engine = make_engine(model, secrets, config);

    let samples = vec![0.25f32, -0.5, 2.0, -2.0, f32::NAN];
    let mut padded = samples.clone();
    padded.resize(2_000, 0.0); // 125 ms -> 3 binary frames (800 + 800 + 400).

    let transcript = engine
        .transcribe(&padded, options("en"))
        .expect("transcribe");
    assert_eq!(transcript.raw_text, "Hello world");
    assert_eq!(*received_format.lock().unwrap(), "pcm_f32le");
    assert_eq!(*frame_counts.lock().unwrap(), 3);

    let raw = received_bytes.lock().unwrap();
    assert_eq!(raw.len(), 2_000 * 4);
    let first_five: Vec<f32> = raw[..20]
        .as_chunks::<4>()
        .0
        .iter()
        .map(|&c| f32::from_le_bytes(c))
        .collect();
    assert_eq!(first_five, vec![0.25, -0.5, 1.0, -1.0, 0.0]);
}

#[test]
fn empty_audio_session_finishes_with_empty_transcript() {
    let server = LocalServer::start(|stream| async move {
        let mut ws = accept_async(stream).await.unwrap();
        let _start = ws.next().await;
        while let Some(Ok(msg)) = ws.next().await {
            if msg.is_close() {
                break;
            }
        }
    });

    let secrets = Arc::new(MemorySecretStore::with_secret("soniox.api_key", "sk-empty"));
    let engine = make_engine(
        sample_catalog_entry(&server.ws_url()),
        secrets,
        test_config(),
    );
    let mut session = engine.start(streaming_options("en")).unwrap();
    assert_eq!(session.partial_transcript().unwrap(), None);

    let transcript = session.finish().unwrap();
    assert_eq!(transcript.raw_text, "");
    assert!(transcript.segments.is_empty());
    assert_eq!(transcript.audio_duration_ms, 0);
    assert!(!transcript.is_partial);
}

#[test]
fn idle_session_sends_keepalive_control_messages() {
    let keepalives = Arc::new(Mutex::new(0usize));
    let keepalives_srv = Arc::clone(&keepalives);

    let server = LocalServer::start(move |stream| {
        let keepalives = Arc::clone(&keepalives_srv);
        async move {
            let mut ws = accept_async(stream).await.unwrap();
            let _start = ws.next().await;
            while let Some(Ok(msg)) = ws.next().await {
                if let Message::Text(text) = msg
                    && !text.is_empty()
                    && let Ok(val) = serde_json::from_str::<Value>(&text)
                    && val["type"] == "keepalive"
                {
                    *keepalives.lock().unwrap() += 1;
                }
            }
        }
    });

    let mut config = test_config();
    config.keepalive_interval_ms = 40;
    let secrets = Arc::new(MemorySecretStore::with_secret(
        "soniox.api_key",
        "sk-keepalive",
    ));
    let engine = make_engine(sample_catalog_entry(&server.ws_url()), secrets, config);

    let mut session = engine.start(streaming_options("en")).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while *keepalives.lock().unwrap() == 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        *keepalives.lock().unwrap() >= 1,
        "expected at least one keepalive control frame while idle"
    );
    session.cancel().unwrap();
}
