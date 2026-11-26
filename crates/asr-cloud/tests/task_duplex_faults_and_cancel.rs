#[allow(dead_code)]
mod support;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use dictation_api::AsrEngine;
use dictation_types::ErrorKind;
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use support::{
    LocalServer, MemorySecretStore, dashscope_catalog_entry, make_engine, options, ramp,
    streaming_options, task_started_frame, test_config,
};
use tokio_tungstenite::accept_async;
use tokio_tungstenite::tungstenite::Message;

#[test]
fn finalize_timeout_mid_stream_disconnect_and_premature_close_fail_cleanly() {
    let saw_finish = Arc::new(Mutex::new(false));
    let saw_srv = Arc::clone(&saw_finish);
    let timeout_server = LocalServer::start(move |stream| {
        let saw_srv = Arc::clone(&saw_srv);
        async move {
            let mut ws = accept_async(stream).await.unwrap();
            let start = ws.next().await.unwrap().unwrap();
            let parsed: Value = serde_json::from_str(start.to_text().unwrap()).unwrap();
            let task_id = parsed["header"]["task_id"].as_str().unwrap().to_owned();
            ws.send(Message::Text(
                task_started_frame(&task_id).to_string().into(),
            ))
            .await
            .unwrap();
            while let Some(Ok(msg)) = ws.next().await {
                if let Message::Text(text) = msg
                    && let Ok(val) = serde_json::from_str::<Value>(&text)
                    && val["header"]["action"] == "finish-task"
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
    let engine = make_engine(
        dashscope_catalog_entry(&timeout_server.ws_url_with_path("/api-ws/v1/inference")),
        Arc::new(MemorySecretStore::with_secret("dashscope.api_key", "sk-to")),
        config,
    );
    let started = Instant::now();
    let err = engine
        .transcribe(&ramp(1_600), options("en"))
        .expect_err("silent server after finish-task must time out");
    assert!(*saw_finish.lock().unwrap());
    assert_eq!(err.kind, ErrorKind::Timeout);
    assert!(err.retryable);
    assert!(started.elapsed() < Duration::from_secs(2));

    let drop_mid = LocalServer::start(|stream| async move {
        let mut ws = accept_async(stream).await.unwrap();
        let start = ws.next().await.unwrap().unwrap();
        let parsed: Value = serde_json::from_str(start.to_text().unwrap()).unwrap();
        let task_id = parsed["header"]["task_id"].as_str().unwrap().to_owned();
        ws.send(Message::Text(
            task_started_frame(&task_id).to_string().into(),
        ))
        .await
        .unwrap();
        while let Some(Ok(msg)) = ws.next().await {
            if msg.is_binary() {
                drop(ws);
                break;
            }
        }
    });
    let engine = make_engine(
        dashscope_catalog_entry(&drop_mid.ws_url_with_path("/api-ws/v1/inference")),
        Arc::new(MemorySecretStore::with_secret(
            "dashscope.api_key",
            "sk-drop",
        )),
        test_config(),
    );
    let err = engine
        .transcribe(&ramp(1_600), options("en"))
        .expect_err("mid-stream disconnect must fail");
    assert_eq!(err.kind, ErrorKind::Network);
    assert!(err.retryable);

    let close_before_done = LocalServer::start(|stream| async move {
        let mut ws = accept_async(stream).await.unwrap();
        let start = ws.next().await.unwrap().unwrap();
        let parsed: Value = serde_json::from_str(start.to_text().unwrap()).unwrap();
        let task_id = parsed["header"]["task_id"].as_str().unwrap().to_owned();
        ws.send(Message::Text(
            task_started_frame(&task_id).to_string().into(),
        ))
        .await
        .unwrap();
        while let Some(Ok(msg)) = ws.next().await {
            if let Message::Text(text) = msg
                && let Ok(val) = serde_json::from_str::<Value>(&text)
                && val["header"]["action"] == "finish-task"
            {
                let _ = ws.close(None).await;
                break;
            }
        }
    });
    let engine = make_engine(
        dashscope_catalog_entry(&close_before_done.ws_url_with_path("/api-ws/v1/inference")),
        Arc::new(MemorySecretStore::with_secret(
            "dashscope.api_key",
            "sk-drop2",
        )),
        test_config(),
    );
    let err = engine
        .transcribe(&ramp(1_600), options("en"))
        .expect_err("closing before task-finished must fail");
    assert_eq!(err.kind, ErrorKind::Network);
    assert!(err.retryable);
}

#[test]
fn cancel_interrupt_ping_keepalive_and_empty_audio_work_as_expected() {
    let pings = Arc::new(Mutex::new(0usize));
    let pings_srv = Arc::clone(&pings);
    let closed_on_server = Arc::new(Mutex::new(false));
    let closed_srv = Arc::clone(&closed_on_server);

    let server = LocalServer::start(move |stream| {
        let pings = Arc::clone(&pings_srv);
        let closed = Arc::clone(&closed_srv);
        async move {
            let mut ws = accept_async(stream).await.unwrap();
            let start = ws.next().await.unwrap().unwrap();
            let parsed: Value = serde_json::from_str(start.to_text().unwrap()).unwrap();
            let task_id = parsed["header"]["task_id"].as_str().unwrap().to_owned();
            ws.send(Message::Text(
                task_started_frame(&task_id).to_string().into(),
            ))
            .await
            .unwrap();

            while let Some(Ok(msg)) = ws.next().await {
                match msg {
                    Message::Ping(payload) => {
                        *pings.lock().unwrap() += 1;
                        let _ = ws.send(Message::Pong(payload)).await;
                    }
                    Message::Text(text) => {
                        if let Ok(val) = serde_json::from_str::<Value>(&text)
                            && val["header"]["action"] == "finish-task"
                        {
                            tokio::time::sleep(Duration::from_secs(5)).await;
                            break;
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

    let engine = make_engine(
        dashscope_catalog_entry(&server.ws_url_with_path("/api-ws/v1/inference")),
        Arc::new(MemorySecretStore::with_secret(
            "dashscope.api_key",
            "sk-cancel",
        )),
        config,
    );

    let mut session = engine.start(streaming_options("en")).unwrap();
    let deadline = Instant::now() + Duration::from_secs(2);
    while *pings.lock().unwrap() == 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(*pings.lock().unwrap() >= 1);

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
        .expect_err("interrupt must abort pending finish-task");
    handle.join().unwrap();
    assert_eq!(err.kind, ErrorKind::Cancelled);
    assert!(started.elapsed() < Duration::from_secs(2));

    let mut empty_session = engine.start(streaming_options("en")).unwrap();
    let empty = empty_session.finish().unwrap();
    assert_eq!(empty.raw_text, "");
    assert!(empty.segments.is_empty());
    assert_eq!(empty.audio_duration_ms, 0);
    assert!(!empty.is_partial);

    let stalled_start = LocalServer::start(|stream| async move {
        let mut ws = accept_async(stream).await.unwrap();
        let _run_task = ws.next().await;
        tokio::time::sleep(Duration::from_secs(5)).await;
    });
    let mut long_connect = test_config();
    long_connect.connect_timeout_ms = 5_000;
    let engine_stalled = make_engine(
        dashscope_catalog_entry(&stalled_start.ws_url_with_path("/api-ws/v1/inference")),
        Arc::new(MemorySecretStore::with_secret(
            "dashscope.api_key",
            "sk-int-start",
        )),
        long_connect,
    );
    let interrupter = engine_stalled.clone();
    let handle = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(60));
        interrupter.interrupt();
    });
    let started = Instant::now();
    let err = match engine_stalled.start(options("en")) {
        Ok(_) => panic!("interrupt must abort stalled task-started wait"),
        Err(err) => err,
    };
    handle.join().unwrap();
    assert_eq!(err.kind, ErrorKind::Cancelled);
    assert!(started.elapsed() < Duration::from_secs(2));
}
