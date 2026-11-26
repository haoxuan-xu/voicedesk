//! Parsing tests driven by verbatim API documentation samples and documented error shapes.

#[allow(dead_code)]
mod support;

use std::sync::Arc;

use dictation_api::AsrEngine;
use dictation_types::{ErrorKind, Language, TokenUsage};
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use support::{
    LocalServer, MemorySecretStore, dashscope_catalog_entry, deepgram_catalog_entry, make_engine,
    options, push_audio_and_wait_for_partial, ramp, sample_catalog_entry, streaming_options,
    test_config,
};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::StatusCode;
use tokio_tungstenite::{accept_async, accept_hdr_async};

const TOKEN_STREAM_FIXTURE: &str = include_str!("fixtures/token_stream_samples.json");
const QUERY_STREAM_FIXTURE: &str = include_str!("fixtures/query_stream_samples.json");
const TASK_DUPLEX_FIXTURE: &str = include_str!("fixtures/task_duplex_samples.json");

fn load_fixture(raw: &str) -> Value {
    serde_json::from_str(raw).expect("valid JSON fixture")
}

#[test]
fn token_stream_parses_documented_streaming_frames_and_errors() {
    let fixture = load_fixture(TOKEN_STREAM_FIXTURE);
    let stream_fixture = fixture.clone();

    let stream_server = LocalServer::start(move |stream| {
        let fixture = stream_fixture.clone();
        async move {
            let mut ws = accept_async(stream).await.expect("ws accept");
            let _start = ws.next().await.expect("start frame").expect("ok");

            let updates = fixture["streamingUpdates"].as_array().unwrap();
            let mut audio_frames = 0usize;
            while let Some(Ok(msg)) = ws.next().await {
                match msg {
                    Message::Binary(_) => {
                        audio_frames += 1;
                        if audio_frames == 1 {
                            for frame in &updates[..3] {
                                ws.send(Message::Text(frame.to_string().into()))
                                    .await
                                    .unwrap();
                            }
                        } else if audio_frames == 2 {
                            for frame in &updates[3..] {
                                ws.send(Message::Text(frame.to_string().into()))
                                    .await
                                    .unwrap();
                            }
                        }
                    }
                    Message::Text(text) => {
                        if text.is_empty() {
                            ws.send(Message::Text(fixture["finished"].to_string().into()))
                                .await
                                .unwrap();
                            let _ = ws.close(None).await;
                            break;
                        }
                        let ctrl: Value = serde_json::from_str(&text).unwrap();
                        if ctrl["type"] == "finalize" {
                            ws.send(Message::Text(
                                fixture["constructedFinalizeFrame"].to_string().into(),
                            ))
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
    config.audio_chunk_ms = 100;
    let engine = make_engine(
        sample_catalog_entry(&stream_server.ws_url()),
        Arc::new(MemorySecretStore::with_secret("soniox.api_key", "sk-doc")),
        config.clone(),
    );

    let mut session = engine.start(streaming_options("en")).unwrap();
    let partial = push_audio_and_wait_for_partial(&mut session, &ramp(1_600), "How are you");
    assert!(partial.is_partial);
    let _ = push_audio_and_wait_for_partial(&mut session, &ramp(1_600), "How are you doing?");
    let final_transcript = session.finish().unwrap();
    assert_eq!(final_transcript.raw_text, "How are you doing?");
    assert_eq!(final_transcript.segments.len(), 1);

    let word_fixture = fixture.clone();
    let word_server = LocalServer::start(move |stream| {
        let fixture = word_fixture.clone();
        async move {
            let mut ws = accept_async(stream).await.expect("ws accept");
            let _start = ws.next().await.expect("start frame").expect("ok");

            let mut word_sent = false;
            while let Some(Ok(msg)) = ws.next().await {
                match msg {
                    Message::Binary(_) if !word_sent => {
                        word_sent = true;
                        ws.send(Message::Text(fixture["speakerWord"].to_string().into()))
                            .await
                            .unwrap();
                    }
                    Message::Text(text) => {
                        if text.is_empty() {
                            ws.send(Message::Text(fixture["finished"].to_string().into()))
                                .await
                                .unwrap();
                            let _ = ws.close(None).await;
                            break;
                        }
                        let ctrl: Value = serde_json::from_str(&text).unwrap();
                        if ctrl["type"] == "finalize" {
                            ws.send(Message::Text(
                                fixture["constructedFinalizeFrame"].to_string().into(),
                            ))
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

    let word_engine = make_engine(
        sample_catalog_entry(&word_server.ws_url()),
        Arc::new(MemorySecretStore::with_secret("soniox.api_key", "sk-doc")),
        config,
    );
    let word_transcript = word_engine.transcribe(&ramp(1_600), options("en")).unwrap();
    assert_eq!(word_transcript.raw_text, "Hello");
    assert_eq!(word_transcript.segments.len(), 1);
    assert_eq!(word_transcript.segments[0].start_ms, 600);
    assert_eq!(word_transcript.segments[0].end_ms, 760);
    assert!((word_transcript.segments[0].confidence.unwrap() - 0.97).abs() < 1e-4);

    let err_payload = fixture["serviceUnavailableError"].to_string();
    let err_server = LocalServer::start(move |stream| {
        let err_payload = err_payload.clone();
        async move {
            let mut ws = accept_async(stream).await.unwrap();
            let _start = ws.next().await;
            if let Some(Ok(_)) = ws.next().await {
                ws.send(Message::Text(err_payload.into())).await.unwrap();
                let _ = ws.close(None).await;
                while let Some(Ok(_)) = ws.next().await {}
            }
        }
    });
    let err_engine = make_engine(
        sample_catalog_entry(&err_server.ws_url()),
        Arc::new(MemorySecretStore::with_secret("soniox.api_key", "sk-doc")),
        test_config(),
    );
    let err = err_engine
        .transcribe(&ramp(1_600), options("en"))
        .expect_err("503 error frame must fail");
    assert_eq!(err.kind, ErrorKind::AsrEngine);
    assert!(err.retryable);
    assert!(err.message.contains("service_unavailable"), "{err}");
    assert!(
        err.message.contains("3d37a3bd-5078-47ee-a369-b204e3bbedda"),
        "{err}"
    );

    let handshake_body = fixture["constructedNumericCodeHandshakeError"].to_string();
    let handshake_server = LocalServer::start(move |stream| {
        let handshake_body = handshake_body.clone();
        async move {
            #[allow(clippy::result_large_err)]
            let _ = accept_hdr_async(stream, move |_req: &Request, _resp: Response| {
                let mut err = ErrorResponse::new(Some(handshake_body.clone()));
                *err.status_mut() = StatusCode::UNAUTHORIZED;
                Err(err)
            })
            .await;
        }
    });
    let handshake_engine = make_engine(
        sample_catalog_entry(&handshake_server.ws_url()),
        Arc::new(MemorySecretStore::with_secret("soniox.api_key", "sk-bad")),
        test_config(),
    );
    let err = match handshake_engine.start(options("en")) {
        Ok(_) => panic!("401 handshake must fail"),
        Err(err) => err,
    };
    assert_eq!(err.kind, ErrorKind::AuthenticationFailed);
    assert!(!err.retryable);
    assert!(
        err.message.contains("Missing API key."),
        "numeric error_code must not drop error_message: {err}"
    );
    assert!(
        err.message.contains("3d37a3bd-5078-47ee-a369-b204e3bbedda"),
        "numeric error_code must not drop request_id: {err}"
    );
}

#[test]
fn query_stream_parses_documented_results_metadata_and_schema_error() {
    let fixture = load_fixture(QUERY_STREAM_FIXTURE);
    let server_fixture = fixture.clone();

    let server = LocalServer::start(move |stream| {
        let fixture = server_fixture.clone();
        async move {
            let mut ws = accept_async(stream).await.expect("ws accept");
            let mut audio_received = false;

            while let Some(Ok(msg)) = ws.next().await {
                match msg {
                    Message::Binary(_) if !audio_received => {
                        audio_received = true;
                        for key in ["schemaError", "resultsSingle", "resultsMulti"] {
                            ws.send(Message::Text(fixture[key].to_string().into()))
                                .await
                                .unwrap();
                        }
                    }
                    Message::Text(text) => {
                        if serde_json::from_str::<Value>(&text)
                            .is_ok_and(|ctrl| ctrl["type"] == "CloseStream")
                        {
                            ws.send(Message::Text(fixture["metadata"].to_string().into()))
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

    let engine = make_engine(
        deepgram_catalog_entry(&server.ws_url_with_path("/v1/listen")),
        Arc::new(MemorySecretStore::with_secret("deepgram.api_key", "dg-doc")),
        test_config(),
    );
    let transcript = engine.transcribe(&ramp(1_600), options("en+es")).unwrap();

    assert_eq!(transcript.segments.len(), 2);
    assert_eq!(transcript.segments[0].text, "Tell me more about this.");
    assert_eq!(transcript.segments[0].start_ms, 5_990);
    assert_eq!(transcript.segments[0].end_ms, 7_970);
    assert!((transcript.segments[0].confidence.unwrap() - 0.999_642_25).abs() < 1e-4);

    assert_eq!(
        transcript.segments[1].text,
        "veo que actualmente cuenta con cobertura integral"
    );
    assert_eq!(transcript.segments[1].start_ms, 2_840);
    assert_eq!(transcript.segments[1].end_ms, 5_750);
    assert_eq!(
        transcript.segments[1].language,
        Some(Language::parse("es").unwrap())
    );
}

#[test]
fn task_duplex_parses_documented_server_events_and_failure() {
    let fixture = load_fixture(TASK_DUPLEX_FIXTURE);
    let stream_fixture = fixture.clone();

    let server = LocalServer::start(move |stream| {
        let fixture = stream_fixture.clone();
        async move {
            let mut ws = accept_async(stream).await.expect("ws accept");
            let _run_task = ws.next().await.expect("run-task").expect("ok");

            for key in ["taskStarted", "sentenceBegin", "heartbeat"] {
                ws.send(Message::Text(fixture[key].to_string().into()))
                    .await
                    .unwrap();
            }

            let mut audio_received = false;
            while let Some(Ok(msg)) = ws.next().await {
                match msg {
                    Message::Binary(_) if !audio_received => {
                        audio_received = true;
                        ws.send(Message::Text(fixture["interimSentence"].to_string().into()))
                            .await
                            .unwrap();
                    }
                    Message::Text(text) => {
                        if serde_json::from_str::<Value>(&text)
                            .is_ok_and(|ctrl| ctrl["header"]["action"] == "finish-task")
                        {
                            for key in ["finalSentence", "taskFinished"] {
                                ws.send(Message::Text(fixture[key].to_string().into()))
                                    .await
                                    .unwrap();
                            }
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

    let engine = make_engine(
        dashscope_catalog_entry(&server.ws_url_with_path("/api-ws/v1/inference")),
        Arc::new(MemorySecretStore::with_secret(
            "dashscope.api_key",
            "sk-doc",
        )),
        test_config(),
    );
    let mut session = engine.start(streaming_options("zh")).unwrap();
    let partial = push_audio_and_wait_for_partial(&mut session, &ramp(1_600), "情感");
    assert_eq!(partial.segments.len(), 1);
    assert!(!partial.segments[0].is_final);
    assert_eq!(partial.segments[0].start_ms, 0);
    assert_eq!(partial.segments[0].end_ms, 320);

    let final_transcript = session.finish().unwrap();
    assert_eq!(
        final_transcript.raw_text,
        "请把漆原项目的报告发给罗科，下周我们要上线悬枢系统。"
    );
    assert_eq!(final_transcript.segments.len(), 1);
    assert_eq!(final_transcript.segments[0].start_ms, 160);
    assert_eq!(final_transcript.segments[0].end_ms, 6_360);
    assert_eq!(
        final_transcript.token_usage,
        Some(TokenUsage {
            prompt_tokens: 80,
            completion_tokens: 16,
            total_tokens: 96,
        })
    );

    let failed_payload = fixture["taskFailed"].to_string();
    let fail_server = LocalServer::start(move |stream| {
        let failed_payload = failed_payload.clone();
        async move {
            let mut ws = accept_async(stream).await.unwrap();
            let _run_task = ws.next().await;
            ws.send(Message::Text(failed_payload.into())).await.unwrap();
            let _ = ws.close(None).await;
            while let Some(Ok(_)) = ws.next().await {}
        }
    });
    let fail_engine = make_engine(
        dashscope_catalog_entry(&fail_server.ws_url_with_path("/api-ws/v1/inference")),
        Arc::new(MemorySecretStore::with_secret(
            "dashscope.api_key",
            "sk-doc",
        )),
        test_config(),
    );
    let err = match fail_engine.start(options("zh")) {
        Ok(_) => panic!("task-failed must fail start"),
        Err(err) => err,
    };
    assert_eq!(err.kind, ErrorKind::AsrEngine);
    assert!(!err.retryable);
    assert!(err.message.contains("UNSUPPORTED_FORMAT"), "{err}");
    assert!(
        err.message.contains("9272a5a2-8df4-4f2d-af0e-e544c17f3e42"),
        "{err}"
    );
}
