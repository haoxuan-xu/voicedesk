#[allow(dead_code)]
mod support;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use dictation_api::AsrEngine;
use dictation_types::TokenUsage;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use support::{
    LocalServer, MemorySecretStore, dashscope_catalog_entry, make_engine,
    push_audio_and_wait_for_partial, ramp, streaming_options, task_finished_frame,
    task_started_frame, test_config,
};
use tokio_tungstenite::accept_async;
use tokio_tungstenite::tungstenite::Message;

#[test]
fn streaming_waits_for_task_started_alternates_sentences_ignores_heartbeats_and_finishes() {
    #[derive(Default)]
    struct Recorded {
        events: Vec<String>,
        run_task_id: String,
        finish_task_id: String,
        audio_before_finish: Vec<u8>,
    }

    let recorded = Arc::new(Mutex::new(Recorded::default()));
    let recorded_srv = Arc::clone(&recorded);

    let server = LocalServer::start(move |stream| {
        let recorded = Arc::clone(&recorded_srv);
        async move {
            let mut ws = accept_async(stream).await.expect("ws accept");
            let first = ws.next().await.expect("run-task").expect("ok");
            let run_task: Value = serde_json::from_str(first.to_text().unwrap()).unwrap();
            assert_eq!(run_task["header"]["action"], "run-task");
            assert_eq!(run_task["header"]["streaming"], "duplex");
            let task_id = run_task["header"]["task_id"].as_str().unwrap().to_owned();
            assert_eq!(task_id.len(), 32);
            assert!(task_id.bytes().all(|b| b.is_ascii_hexdigit()));

            {
                let mut rec = recorded.lock().unwrap();
                rec.run_task_id = task_id.clone();
                rec.events.push("run-task".to_owned());
            }

            tokio::time::sleep(Duration::from_millis(25)).await;
            ws.send(Message::Text(
                task_started_frame(&task_id).to_string().into(),
            ))
            .await
            .unwrap();

            let sentence_begin = json!({
                "header": {"task_id": task_id, "event": "result-generated", "attributes": {}},
                "payload": {
                    "output": {
                        "sentence": {
                            "sentence_id": 1,
                            "begin_time": 0,
                            "end_time": null,
                            "text": "",
                            "sentence_begin": true,
                            "sentence_end": false,
                            "words": []
                        }
                    }
                }
            });
            ws.send(Message::Text(sentence_begin.to_string().into()))
                .await
                .unwrap();

            let heartbeat = json!({
                "header": {"task_id": task_id, "event": "result-generated", "attributes": {}},
                "payload": {
                    "output": {
                        "sentence": {
                            "sentence_id": 0,
                            "begin_time": 0,
                            "end_time": null,
                            "text": "",
                            "sentence_end": false,
                            "heartbeat": true,
                            "words": []
                        }
                    },
                    "usage": {"duration": 1}
                }
            });
            ws.send(Message::Text(heartbeat.to_string().into()))
                .await
                .unwrap();

            let mut audio_frames = 0usize;
            while let Some(Ok(msg)) = ws.next().await {
                match msg {
                    Message::Binary(bytes) => {
                        recorded
                            .lock()
                            .unwrap()
                            .audio_before_finish
                            .extend_from_slice(&bytes);
                        audio_frames += 1;
                        if audio_frames == 1 {
                            let interim = json!({
                                "header": {"task_id": task_id, "event": "result-generated", "attributes": {}},
                                "payload": {
                                    "output": {
                                        "sentence": {
                                            "sentence_id": 1,
                                            "begin_time": 100,
                                            "end_time": null,
                                            "text": "Please send",
                                            "sentence_end": false,
                                            "words": [
                                                {"begin_time": 100, "end_time": 420, "text": "Please", "punctuation": ""},
                                                {"begin_time": 420, "end_time": 780, "text": " send", "punctuation": ""}
                                            ]
                                        }
                                    }
                                }
                            });
                            ws.send(Message::Text(interim.to_string().into()))
                                .await
                                .unwrap();
                        } else if audio_frames == 2 {
                            let final1 = json!({
                                "header": {"task_id": task_id, "event": "result-generated", "attributes": {}},
                                "payload": {
                                    "output": {
                                        "sentence": {
                                            "sentence_id": 1,
                                            "begin_time": 100,
                                            "end_time": 1400,
                                            "text": "Please send the report. ",
                                            "sentence_end": true,
                                            "words": []
                                        }
                                    },
                                    "usage": {
                                        "duration": 2,
                                        "input_tokens": 20,
                                        "output_tokens": 5,
                                        "total_tokens": 25
                                    }
                                }
                            });
                            ws.send(Message::Text(final1.to_string().into()))
                                .await
                                .unwrap();
                            let interim2 = json!({
                                "header": {"task_id": task_id, "event": "result-generated", "attributes": {}},
                                "payload": {
                                    "output": {
                                        "sentence": {
                                            "sentence_id": 2,
                                            "begin_time": 1500,
                                            "end_time": null,
                                            "text": "To Kel",
                                            "sentence_end": false,
                                            "words": [
                                                {"begin_time": 1500, "end_time": 1900, "text": "To Kel", "punctuation": ""}
                                            ]
                                        }
                                    }
                                }
                            });
                            ws.send(Message::Text(interim2.to_string().into()))
                                .await
                                .unwrap();
                        }
                    }
                    Message::Text(text) => {
                        let ctrl: Value = serde_json::from_str(&text).unwrap();
                        if ctrl["header"]["action"] == "finish-task" {
                            {
                                let mut rec = recorded.lock().unwrap();
                                rec.finish_task_id =
                                    ctrl["header"]["task_id"].as_str().unwrap().to_owned();
                                rec.events.push("finish-task".to_owned());
                            }
                            let final2 = json!({
                                "header": {"task_id": task_id, "event": "result-generated", "attributes": {}},
                                "payload": {
                                    "output": {
                                        "sentence": {
                                            "sentence_id": 2,
                                            "begin_time": 1500,
                                            "end_time": 2600,
                                            "text": "To Kelyra before Friday. ",
                                            "sentence_end": true,
                                            "words": []
                                        }
                                    }
                                }
                            });
                            ws.send(Message::Text(final2.to_string().into()))
                                .await
                                .unwrap();
                            let finished = task_finished_frame(
                                &task_id,
                                json!({
                                    "duration": 3,
                                    "input_tokens": 50,
                                    "output_tokens": 13,
                                    "total_tokens": 63
                                }),
                            );
                            ws.send(Message::Text(finished.to_string().into()))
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
    config.trailing_silence_ms = 500;
    config.audio_chunk_ms = 100;

    let endpoint = server.ws_url_with_path("/api-ws/v1/inference");
    let secrets = Arc::new(MemorySecretStore::with_secret(
        "dashscope.api_key",
        "sk-dash-live",
    ));
    let engine = make_engine(dashscope_catalog_entry(&endpoint), secrets, config);

    let mut session = engine
        .start(streaming_options("en"))
        .expect("start waits for task-started");
    assert_eq!(session.partial_transcript().unwrap(), None);

    let chunk1 = ramp(1_600);
    let partial1 = push_audio_and_wait_for_partial(&mut session, &chunk1, "Please send");
    assert!(partial1.is_partial);
    assert_eq!(partial1.segments.len(), 1);
    assert!(!partial1.segments[0].is_final);
    assert_eq!(partial1.segments[0].start_ms, 100);
    assert_eq!(partial1.segments[0].end_ms, 780);
    assert_eq!(session.push_audio(&[]).unwrap(), None);

    let chunk2 = ramp(1_600);
    let partial2 =
        push_audio_and_wait_for_partial(&mut session, &chunk2, "Please send the report. To Kel");
    assert_eq!(partial2.segments.len(), 2);
    assert!(partial2.segments[0].is_final);
    assert_eq!(partial2.segments[0].text, "Please send the report. ");
    assert_eq!(partial2.segments[0].start_ms, 100);
    assert_eq!(partial2.segments[0].end_ms, 1_400);
    assert!(!partial2.segments[1].is_final);
    assert_eq!(partial2.segments[1].text, "To Kel");
    assert_eq!(partial2.segments[1].start_ms, 1_500);
    assert_eq!(partial2.segments[1].end_ms, 1_900);

    let final_transcript = session.finish().expect("finish session");
    assert!(!final_transcript.is_partial);
    assert_eq!(
        final_transcript.raw_text,
        "Please send the report. To Kelyra before Friday."
    );
    assert_eq!(final_transcript.segments.len(), 2);
    assert!(final_transcript.segments.iter().all(|s| s.is_final));
    assert_eq!(
        final_transcript.segments[0].text,
        "Please send the report. "
    );
    assert_eq!(
        final_transcript.segments[1].text,
        "To Kelyra before Friday."
    );
    assert_eq!(final_transcript.segments[1].start_ms, 1_500);
    assert_eq!(final_transcript.segments[1].end_ms, 2_600);
    assert_eq!(final_transcript.audio_duration_ms, 200);
    assert_eq!(
        final_transcript.token_usage,
        Some(TokenUsage {
            prompt_tokens: 50,
            completion_tokens: 13,
            total_tokens: 63,
        })
    );
    assert_eq!(
        final_transcript.request_routes[0].endpoint.as_deref(),
        Some(endpoint.as_str())
    );

    let rec = recorded.lock().unwrap();
    assert_eq!(rec.events, vec!["run-task", "finish-task"]);
    assert_eq!(rec.run_task_id, rec.finish_task_id);

    let expected_user_bytes = 3_200 * 2;
    let expected_silence_bytes = 8_000 * 2;
    assert_eq!(
        rec.audio_before_finish.len(),
        expected_user_bytes + expected_silence_bytes
    );
    assert!(
        rec.audio_before_finish[expected_user_bytes..]
            .iter()
            .all(|&b| b == 0)
    );

    assert!(session.push_audio(&chunk1).is_err());
    assert!(session.finish().is_err());
    session.cancel().expect("cancel after finish is idempotent");
}
