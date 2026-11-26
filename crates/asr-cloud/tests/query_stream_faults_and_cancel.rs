#[allow(dead_code)]
mod support;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use dictation_api::AsrEngine;
use dictation_types::ErrorKind;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use support::{
    LocalServer, MemorySecretStore, deepgram_catalog_entry, make_engine, metadata_frame, options,
    ramp, results_frame, streaming_options, test_config,
};
use tokio_tungstenite::accept_async;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;

#[test]
fn finalize_timeout_fails_when_server_never_sends_metadata_after_close_stream() {
    let saw_close_stream = Arc::new(Mutex::new(false));
    let saw_srv = Arc::clone(&saw_close_stream);

    let server = LocalServer::start(move |stream| {
        let saw_srv = Arc::clone(&saw_srv);
        async move {
            let mut ws = accept_async(stream).await.unwrap();
            while let Some(Ok(msg)) = ws.next().await {
                if let Message::Text(text) = msg
                    && let Ok(val) = serde_json::from_str::<Value>(&text)
                    && val["type"] == "CloseStream"
                {
                    *saw_srv.lock().unwrap() = true;
                    tokio::time::sleep(Duration::from_secs(5)).await;
                    break;
                }
            }
        }
    });

    let mut config = test_config();
    config.trailing_silence_ms = 50;
    config.finalize_timeout_ms = 150;

    let secrets = Arc::new(MemorySecretStore::with_secret(
        "deepgram.api_key",
        "dg-timeout",
    ));
    let engine = make_engine(
        deepgram_catalog_entry(&server.ws_url_with_path("/v1/listen")),
        secrets,
        config,
    );

    let started = Instant::now();
    let err = engine
        .transcribe(&ramp(1_600), options("en"))
        .expect_err("silent server after CloseStream must time out");
    assert!(*saw_close_stream.lock().unwrap());
    assert_eq!(err.kind, ErrorKind::Timeout);
    assert!(err.retryable);
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[test]
fn abrupt_disconnect_and_protocol_close_codes_map_to_expected_errors() {
    let drop_mid = LocalServer::start(|stream| async move {
        let mut ws = accept_async(stream).await.unwrap();
        while let Some(Ok(msg)) = ws.next().await {
            if msg.is_binary() {
                drop(ws);
                break;
            }
        }
    });

    let secrets = Arc::new(MemorySecretStore::with_secret(
        "deepgram.api_key",
        "dg-drop",
    ));
    let engine = make_engine(
        deepgram_catalog_entry(&drop_mid.ws_url_with_path("/v1/listen")),
        secrets,
        test_config(),
    );
    let err = engine
        .transcribe(&ramp(1_600), options("en"))
        .expect_err("mid-stream disconnect must fail");
    assert_eq!(err.kind, ErrorKind::Network);
    assert!(err.retryable);

    let close_no_meta = LocalServer::start(|stream| async move {
        let mut ws = accept_async(stream).await.unwrap();
        while let Some(Ok(msg)) = ws.next().await {
            if let Message::Text(text) = msg
                && let Ok(val) = serde_json::from_str::<Value>(&text)
                && val["type"] == "CloseStream"
            {
                let _ = ws.close(None).await;
                break;
            }
        }
    });

    let engine = make_engine(
        deepgram_catalog_entry(&close_no_meta.ws_url_with_path("/v1/listen")),
        Arc::new(MemorySecretStore::with_secret(
            "deepgram.api_key",
            "dg-drop2",
        )),
        test_config(),
    );
    let err = engine
        .transcribe(&ramp(1_600), options("en"))
        .expect_err("closing before Metadata must fail");
    assert_eq!(err.kind, ErrorKind::Network);
    assert!(err.retryable);

    let close_cases = [
        (CloseCode::Policy, "DATA-0000", ErrorKind::AsrEngine, false),
        (CloseCode::Error, "NET-0001", ErrorKind::Timeout, true),
        (CloseCode::Error, "NET-0000", ErrorKind::AsrEngine, true),
    ];
    for (code, reason, expected_kind, expected_retryable) in close_cases {
        let server = LocalServer::start(move |stream| async move {
            let mut ws = accept_async(stream).await.unwrap();
            if let Some(Ok(_)) = ws.next().await {
                let _ = ws
                    .close(Some(CloseFrame {
                        code,
                        reason: reason.into(),
                    }))
                    .await;
                while let Some(Ok(_)) = ws.next().await {}
            }
        });
        let engine = make_engine(
            deepgram_catalog_entry(&server.ws_url_with_path("/v1/listen")),
            Arc::new(MemorySecretStore::with_secret(
                "deepgram.api_key",
                "dg-close",
            )),
            test_config(),
        );
        let err = engine
            .transcribe(&ramp(1_600), options("en"))
            .expect_err(reason);
        assert_eq!(err.kind, expected_kind, "{reason}: {err}");
        assert_eq!(err.retryable, expected_retryable, "{reason}: {err}");
        assert!(err.message.contains(reason), "{reason}: {err}");
    }

    let json_err_server = LocalServer::start(|stream| async move {
        let mut ws = accept_async(stream).await.unwrap();
        if let Some(Ok(_)) = ws.next().await {
            let frame = json!({
                "type": "Error",
                "variant": "InvalidAudio",
                "description": "unsupported audio payload"
            });
            ws.send(Message::Text(frame.to_string().into()))
                .await
                .unwrap();
            let _ = ws.close(None).await;
            while let Some(Ok(_)) = ws.next().await {}
        }
    });
    let engine = make_engine(
        deepgram_catalog_entry(&json_err_server.ws_url_with_path("/v1/listen")),
        Arc::new(MemorySecretStore::with_secret("deepgram.api_key", "dg-err")),
        test_config(),
    );
    let err = engine
        .transcribe(&ramp(1_600), options("en"))
        .expect_err("non-SchemaError Error frame must fail");
    assert_eq!(err.kind, ErrorKind::AsrEngine);
    assert!(!err.retryable);
    assert!(err.message.contains("InvalidAudio"), "{err}");
}

#[test]
fn cancel_interrupt_keepalive_and_empty_audio_work_as_expected() {
    let keepalives = Arc::new(Mutex::new(0usize));
    let keepalives_srv = Arc::clone(&keepalives);
    let closed_on_server = Arc::new(Mutex::new(false));
    let closed_srv = Arc::clone(&closed_on_server);

    let server = LocalServer::start(move |stream| {
        let keepalives = Arc::clone(&keepalives_srv);
        let closed = Arc::clone(&closed_srv);
        async move {
            let mut ws = accept_async(stream).await.unwrap();
            while let Some(Ok(msg)) = ws.next().await {
                match msg {
                    Message::Text(text) => {
                        if let Ok(val) = serde_json::from_str::<Value>(&text) {
                            if val["type"] == "KeepAlive" {
                                *keepalives.lock().unwrap() += 1;
                            } else if val["type"] == "CloseStream" {
                                tokio::time::sleep(Duration::from_secs(5)).await;
                                break;
                            }
                        }
                    }
                    Message::Close(_) => break,
                    _ => {}
                }
            }
            *closed.lock().unwrap() = true;
        }
    });

    let mut config = test_config();
    config.keepalive_interval_ms = 40;
    config.finalize_timeout_ms = 5_000;

    let secrets = Arc::new(MemorySecretStore::with_secret(
        "deepgram.api_key",
        "dg-cancel",
    ));
    let engine = make_engine(
        deepgram_catalog_entry(&server.ws_url_with_path("/v1/listen")),
        secrets,
        config,
    );

    let mut session = engine.start(streaming_options("en")).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while *keepalives.lock().unwrap() == 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(*keepalives.lock().unwrap() >= 1);

    session.cancel().unwrap();
    session.cancel().expect("cancel is idempotent");
    assert_eq!(
        session.partial_transcript().unwrap_err().kind,
        ErrorKind::Cancelled
    );

    let deadline = Instant::now() + Duration::from_secs(2);
    while !*closed_on_server.lock().unwrap() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(*closed_on_server.lock().unwrap());

    let mut session2 = engine.start(streaming_options("en")).unwrap();
    session2.push_audio(&ramp(1_600)).unwrap();
    let interrupter = engine.clone();
    let handle = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(60));
        interrupter.interrupt();
    });
    let started = Instant::now();
    let err = session2
        .finish()
        .expect_err("interrupt must abort pending finalize");
    handle.join().unwrap();
    assert_eq!(err.kind, ErrorKind::Cancelled);
    assert!(started.elapsed() < Duration::from_secs(2));

    let mut empty_session = engine.start(streaming_options("en")).unwrap();
    let empty = empty_session.finish().unwrap();
    assert_eq!(empty.raw_text, "");
    assert!(empty.segments.is_empty());
    assert_eq!(empty.audio_duration_ms, 0);
    assert!(!empty.is_partial);
}

#[test]
fn schema_error_keeps_stream_open_and_continues_transcribing() {
    let server = LocalServer::start(|stream| async move {
        let mut ws = accept_async(stream).await.unwrap();
        let mut sent_schema_error = false;
        while let Some(Ok(msg)) = ws.next().await {
            match msg {
                Message::Binary(_) if !sent_schema_error => {
                    sent_schema_error = true;
                    let schema_err = json!({
                        "type": "Error",
                        "variant": "SchemaError",
                        "description": "Could not deserialize last text message: unknown field `keyterm`, expected one of `features`, `keyterms`",
                        "message": "{\"type\": \"Configure\", \"keyterm\": [\"sample\"]}"
                    });
                    ws.send(Message::Text(schema_err.to_string().into()))
                        .await
                        .unwrap();
                    let seg = results_frame("Still connected.", 0.0, 0.9, true, 0.97, &["en"]);
                    ws.send(Message::Text(seg.to_string().into()))
                        .await
                        .unwrap();
                }
                Message::Text(text) => {
                    if serde_json::from_str::<Value>(&text)
                        .is_ok_and(|ctrl| ctrl["type"] == "CloseStream")
                    {
                        ws.send(Message::Text(metadata_frame(0.9).to_string().into()))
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
    });

    let engine = make_engine(
        deepgram_catalog_entry(&server.ws_url_with_path("/v1/listen")),
        Arc::new(MemorySecretStore::with_secret(
            "deepgram.api_key",
            "dg-schema",
        )),
        test_config(),
    );
    let transcript = engine
        .transcribe(&ramp(1_600), options("en"))
        .expect("SchemaError must leave the stream open");
    assert_eq!(transcript.raw_text, "Still connected.");
    assert_eq!(transcript.segments.len(), 1);
    assert_eq!(transcript.segments[0].text, "Still connected.");
}
