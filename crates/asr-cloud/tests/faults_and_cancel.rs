#[allow(dead_code)]
mod support;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use dictation_api::AsrEngine;
use dictation_types::ErrorKind;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use support::{
    LocalServer, MemorySecretStore, make_engine, options, ramp, sample_catalog_entry,
    streaming_options, test_config, with_setting,
};
use tokio_tungstenite::accept_async;
use tokio_tungstenite::tungstenite::Message;

#[test]
fn finalize_timeout_fails_with_retryable_timeout_error() {
    let saw_finalize = Arc::new(Mutex::new(false));
    let saw_finalize_srv = Arc::clone(&saw_finalize);

    let server = LocalServer::start(move |stream| {
        let saw_finalize = Arc::clone(&saw_finalize_srv);
        async move {
            let mut ws = accept_async(stream).await.unwrap();
            let _start = ws.next().await;
            while let Some(Ok(msg)) = ws.next().await {
                if let Message::Text(text) = msg
                    && !text.is_empty()
                    && let Ok(val) = serde_json::from_str::<Value>(&text)
                    && val["type"] == "finalize"
                {
                    *saw_finalize.lock().unwrap() = true;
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
        "soniox.api_key",
        "sk-timeout",
    ));
    let engine = make_engine(sample_catalog_entry(&server.ws_url()), secrets, config);

    let started = Instant::now();
    let err = engine
        .transcribe(&ramp(1_600), options("en"))
        .expect_err("silent server after finalize must time out");
    let elapsed = started.elapsed();

    assert!(*saw_finalize.lock().unwrap());
    assert_eq!(err.kind, ErrorKind::Timeout);
    assert!(err.retryable);
    assert!(
        elapsed < Duration::from_secs(2),
        "timeout waited too long: {elapsed:?}"
    );
}

#[test]
fn connect_timeout_fails_when_server_never_completes_handshake() {
    let server = LocalServer::start(|stream| async move {
        let _keep_open = stream;
        tokio::time::sleep(Duration::from_secs(5)).await;
    });

    let mut config = test_config();
    config.connect_timeout_ms = 150;

    let secrets = Arc::new(MemorySecretStore::with_secret("soniox.api_key", "sk-stall"));
    let engine = make_engine(sample_catalog_entry(&server.ws_url()), secrets, config);

    let err = match engine.start(options("en")) {
        Ok(_) => panic!("stalled handshake must time out"),
        Err(err) => err,
    };
    assert_eq!(err.kind, ErrorKind::Timeout);
    assert!(err.retryable);
}

#[test]
fn abrupt_disconnect_mid_stream_and_before_finalize_fails_with_network_error() {
    let server_mid = LocalServer::start(|stream| async move {
        let mut ws = accept_async(stream).await.unwrap();
        let _start = ws.next().await;
        while let Some(Ok(msg)) = ws.next().await {
            if msg.is_binary() {
                drop(ws);
                break;
            }
        }
    });

    let secrets = Arc::new(MemorySecretStore::with_secret("soniox.api_key", "sk-drop"));
    let engine = make_engine(
        sample_catalog_entry(&server_mid.ws_url()),
        secrets,
        test_config(),
    );
    let err = engine
        .transcribe(&ramp(1_600), options("en"))
        .expect_err("mid-stream disconnect must error");
    assert_eq!(err.kind, ErrorKind::Network);
    assert!(err.retryable);

    let server_fin = LocalServer::start(|stream| async move {
        let mut ws = accept_async(stream).await.unwrap();
        let _start = ws.next().await;
        while let Some(Ok(msg)) = ws.next().await {
            if let Message::Text(text) = msg
                && !text.is_empty()
                && let Ok(val) = serde_json::from_str::<Value>(&text)
                && val["type"] == "finalize"
            {
                let _ = ws.close(None).await;
                break;
            }
        }
    });

    let secrets = Arc::new(MemorySecretStore::with_secret("soniox.api_key", "sk-drop2"));
    let engine = make_engine(
        sample_catalog_entry(&server_fin.ws_url()),
        secrets,
        test_config(),
    );
    let err = engine
        .transcribe(&ramp(1_600), options("en"))
        .expect_err("closing before finalizing must error");
    assert_eq!(err.kind, ErrorKind::Network);
    assert!(err.retryable);
}

#[test]
fn cancelling_a_session_closes_it_and_rejects_further_calls() {
    let closed_on_server = Arc::new(Mutex::new(false));
    let closed_srv = Arc::clone(&closed_on_server);

    let server = LocalServer::start(move |stream| {
        let closed = Arc::clone(&closed_srv);
        async move {
            let mut ws = accept_async(stream).await.unwrap();
            let _start = ws.next().await;
            while let Some(Ok(msg)) = ws.next().await {
                if msg.is_close() {
                    break;
                }
            }
            *closed.lock().unwrap() = true;
        }
    });

    let secrets = Arc::new(MemorySecretStore::with_secret(
        "soniox.api_key",
        "sk-cancel",
    ));
    let engine = make_engine(
        sample_catalog_entry(&server.ws_url()),
        secrets,
        test_config(),
    );

    let mut session = engine.start(streaming_options("en")).unwrap();
    session.push_audio(&ramp(800)).unwrap();
    session.cancel().unwrap();
    session.cancel().expect("cancel is idempotent");

    assert!(session.push_audio(&ramp(800)).is_err());
    assert!(session.finish().is_err());
    assert_eq!(
        session.partial_transcript().unwrap_err().kind,
        ErrorKind::Cancelled
    );

    let deadline = Instant::now() + Duration::from_secs(2);
    while !*closed_on_server.lock().unwrap() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        *closed_on_server.lock().unwrap(),
        "server should observe connection closure after cancel"
    );
}

#[test]
fn interrupt_aborts_pending_finalize_and_allows_subsequent_sessions() {
    let allow_fast = Arc::new(Mutex::new(false));
    let allow_fast_srv = Arc::clone(&allow_fast);

    let server = LocalServer::start(move |stream| {
        let allow_fast = Arc::clone(&allow_fast_srv);
        async move {
            let mut ws = accept_async(stream).await.unwrap();
            let _start = ws.next().await;
            while let Some(Ok(msg)) = ws.next().await {
                match msg {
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
                            if *allow_fast.lock().unwrap() {
                                ws.send(Message::Text(
                                    json!({
                                        "tokens": [
                                            {"text": "recovered", "is_final": true},
                                            {"text": "<fin>", "is_final": true}
                                        ]
                                    })
                                    .to_string()
                                    .into(),
                                ))
                                .await
                                .unwrap();
                            } else {
                                tokio::time::sleep(Duration::from_secs(5)).await;
                                break;
                            }
                        }
                    }
                    Message::Close(_) => break,
                    _ => {}
                }
            }
        }
    });

    let mut config = test_config();
    config.finalize_timeout_ms = 5_000;
    let secrets = Arc::new(MemorySecretStore::with_secret("soniox.api_key", "sk-int"));
    let engine = make_engine(sample_catalog_entry(&server.ws_url()), secrets, config);

    let mut session = engine.start(streaming_options("en")).unwrap();
    session.push_audio(&ramp(1_600)).unwrap();

    let interrupter = engine.clone();
    let handle = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(60));
        interrupter.interrupt();
    });

    let started = Instant::now();
    let err = session
        .finish()
        .expect_err("interrupt must abort pending finalize");
    handle.join().unwrap();

    assert_eq!(err.kind, ErrorKind::Cancelled);
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "interrupt did not unblock promptly: {:?}",
        started.elapsed()
    );

    *allow_fast.lock().unwrap() = true;
    let transcript = engine
        .transcribe(&ramp(1_600), options("en"))
        .expect("session after interrupt should succeed");
    assert_eq!(transcript.raw_text, "recovered");
}

#[test]
fn interrupt_aborts_stalled_connect() {
    let server = LocalServer::start(|stream| async move {
        let _keep_open = stream;
        tokio::time::sleep(Duration::from_secs(5)).await;
    });

    let mut config = test_config();
    config.connect_timeout_ms = 5_000;
    let secrets = Arc::new(MemorySecretStore::with_secret(
        "soniox.api_key",
        "sk-int-conn",
    ));
    let engine = make_engine(sample_catalog_entry(&server.ws_url()), secrets, config);

    let interrupter = engine.clone();
    let handle = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(60));
        interrupter.interrupt();
    });

    let started = Instant::now();
    let err = match engine.start(options("en")) {
        Ok(_) => panic!("interrupt must abort stalled connect"),
        Err(err) => err,
    };
    handle.join().unwrap();

    assert_eq!(err.kind, ErrorKind::Cancelled);
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[test]
fn audio_exceeding_max_duration_is_rejected() {
    let server = LocalServer::start(|stream| async move {
        let mut ws = accept_async(stream).await.unwrap();
        let _start = ws.next().await;
        while let Some(Ok(msg)) = ws.next().await {
            if msg.is_close() {
                break;
            }
        }
    });

    let model = with_setting(
        sample_catalog_entry(&server.ws_url()),
        "maxAudioSecs",
        Some("1"),
    );
    let secrets = Arc::new(MemorySecretStore::with_secret("soniox.api_key", "sk-len"));
    let engine = make_engine(model, secrets, test_config());

    let mut session = engine.start(streaming_options("en")).unwrap();
    session.push_audio(&ramp(16_000)).unwrap();
    let err = session
        .push_audio(&[0.0])
        .expect_err("exceeding maxAudioSecs must fail");
    assert_eq!(err.kind, ErrorKind::Validation);
    session.cancel().unwrap();
}

#[test]
fn wss_connector_initializes_tls_without_panicking() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let unused_port = listener.local_addr().unwrap().port();
    drop(listener);

    let mut config = test_config();
    config.connect_timeout_ms = 500;
    let endpoint = format!("wss://127.0.0.1:{unused_port}/transcribe-websocket");
    let secrets = Arc::new(MemorySecretStore::with_secret("soniox.api_key", "sk-tls"));
    let engine = make_engine(sample_catalog_entry(&endpoint), secrets, config);

    let err = match engine.start(options("en")) {
        Ok(_) => panic!("connecting to closed loopback port must fail"),
        Err(err) => err,
    };
    assert!(
        matches!(err.kind, ErrorKind::Network | ErrorKind::Timeout),
        "expected network or timeout error, got {err}"
    );
}

#[test]
fn push_audio_surfaces_mid_stream_disconnect_and_malformed_server_json() {
    let drop_server = LocalServer::start(|stream| async move {
        let mut ws = accept_async(stream).await.unwrap();
        let _start = ws.next().await;
        if let Some(Ok(_)) = ws.next().await {
            drop(ws);
        }
    });

    let secrets = Arc::new(MemorySecretStore::with_secret("soniox.api_key", "sk-push"));
    let engine = make_engine(
        sample_catalog_entry(&drop_server.ws_url()),
        secrets,
        test_config(),
    );
    let mut session = engine.start(streaming_options("en")).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    let err = match session.push_audio(&ramp(1_600)) {
        Err(err) => err,
        Ok(_) => loop {
            match session.push_audio(&ramp(400)) {
                Err(err) => break err,
                Ok(_) => {
                    assert!(Instant::now() < deadline, "expected disconnect error");
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
        },
    };
    assert_eq!(err.kind, ErrorKind::Network, "unexpected error: {err}");
    let after_end = session
        .push_audio(&ramp(400))
        .expect_err("ended session must reject further audio");
    assert_eq!(after_end.kind, ErrorKind::AsrEngine);

    let bad_json_server = LocalServer::start(|stream| async move {
        let mut ws = accept_async(stream).await.unwrap();
        let _start = ws.next().await;
        ws.send(Message::Text("not valid json".into()))
            .await
            .unwrap();
        let _ = ws.close(None).await;
        while let Some(Ok(_)) = ws.next().await {}
    });

    let secrets = Arc::new(MemorySecretStore::with_secret("soniox.api_key", "sk-json"));
    let engine = make_engine(
        sample_catalog_entry(&bad_json_server.ws_url()),
        secrets,
        test_config(),
    );
    let err = engine
        .transcribe(&ramp(1_600), options("en"))
        .expect_err("malformed JSON must fail");
    assert_eq!(err.kind, ErrorKind::AsrEngine);
}
