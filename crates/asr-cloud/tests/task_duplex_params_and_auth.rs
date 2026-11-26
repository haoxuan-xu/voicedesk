#[allow(dead_code)]
mod support;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use dictation_api::AsrEngine;
use dictation_types::{ErrorKind, Term, TermId, TermKind};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use support::{
    LocalServer, MemorySecretStore, dashscope_catalog_entry, language, make_engine, options, ramp,
    task_finished_frame, task_started_frame, test_config, with_setting,
};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::StatusCode;
use tokio_tungstenite::{accept_async, accept_hdr_async};

#[test]
fn run_task_sends_bearer_auth_language_hints_and_weighted_vocabulary() {
    let captured_auth = Arc::new(Mutex::new(None::<String>));
    let captured_runs = Arc::new(Mutex::new(Vec::<Value>::new()));

    let auth_srv = Arc::clone(&captured_auth);
    let runs_srv = Arc::clone(&captured_runs);

    let server = LocalServer::start(move |stream| {
        let auth_srv = Arc::clone(&auth_srv);
        let runs_srv = Arc::clone(&runs_srv);
        async move {
            #[allow(clippy::result_large_err)]
            let mut ws = accept_hdr_async(stream, move |req: &Request, resp: Response| {
                let auth = req
                    .headers()
                    .get("authorization")
                    .and_then(|v| v.to_str().ok())
                    .map(ToOwned::to_owned);
                *auth_srv.lock().unwrap() = auth;
                Ok(resp)
            })
            .await
            .expect("ws handshake");

            let start = ws.next().await.unwrap().unwrap();
            let parsed: Value = serde_json::from_str(start.to_text().unwrap()).unwrap();
            let task_id = parsed["header"]["task_id"].as_str().unwrap().to_owned();
            runs_srv.lock().unwrap().push(parsed);

            ws.send(Message::Text(
                task_started_frame(&task_id).to_string().into(),
            ))
            .await
            .unwrap();

            while let Some(Ok(msg)) = ws.next().await {
                if let Message::Text(text) = msg {
                    let ctrl: Value = serde_json::from_str(&text).unwrap();
                    if ctrl["header"]["action"] == "finish-task" {
                        let s1 = json!({
                            "header": {"task_id": task_id, "event": "result-generated", "attributes": {}},
                            "payload": {
                                "output": {
                                    "sentence": {
                                        "sentence_id": 1,
                                        "begin_time": 0,
                                        "end_time": 600,
                                        "text": "你好。",
                                        "sentence_end": true,
                                        "words": []
                                    }
                                }
                            }
                        });
                        let s2 = json!({
                            "header": {"task_id": task_id, "event": "result-generated", "attributes": {}},
                            "payload": {
                                "output": {
                                    "sentence": {
                                        "sentence_id": 2,
                                        "begin_time": 650,
                                        "end_time": 1300,
                                        "text": "今天天气不错。",
                                        "sentence_end": true,
                                        "words": []
                                    }
                                }
                            }
                        });
                        ws.send(Message::Text(s1.to_string().into())).await.unwrap();
                        ws.send(Message::Text(s2.to_string().into())).await.unwrap();
                        ws.send(Message::Text(
                            task_finished_frame(&task_id, json!({"duration": 2}))
                                .to_string()
                                .into(),
                        ))
                        .await
                        .unwrap();
                        break;
                    }
                }
            }
        }
    });

    let mut config = test_config();
    config.default_hotword_weight = 3;

    let model = with_setting(
        dashscope_catalog_entry(&server.ws_url_with_path("/api-ws/v1/inference")),
        "maxContextChars",
        Some("25"),
    );
    let secrets = Arc::new(MemorySecretStore::with_secret(
        "dashscope.api_key",
        "sk-dash-secret-value",
    ));
    let engine = make_engine(model, secrets, config);

    let mut opts = options("zh-Hans+zh-Hant+fil+en-US+ja");
    let mut disabled = Term::new(
        TermId::new("t-disabled"),
        "IgnoreMe",
        TermKind::Word,
        language("en"),
    )
    .unwrap();
    disabled.enabled = false;

    opts.hotwords = vec![
        Term::new(
            TermId::new("t-default"),
            "Kelyra",
            TermKind::ProperNoun,
            language("en"),
        )
        .unwrap(),
        disabled,
        Term::new(
            TermId::new("t-high"),
            "VoiceDeck",
            TermKind::ExactSpelling,
            language("en"),
        )
        .unwrap()
        .with_weight(9.0),
        Term::new(TermId::new("t-low"), "Rust", TermKind::Word, language("en"))
            .unwrap()
            .with_weight(0.0),
        Term::new(
            TermId::new("t-dup"),
            "Kelyra",
            TermKind::Word,
            language("en"),
        )
        .unwrap(),
        Term::new(
            TermId::new("t-over-budget"),
            "WayTooLongToFitInBudget",
            TermKind::Word,
            language("en"),
        )
        .unwrap(),
    ];

    let transcript = engine.transcribe(&ramp(1_600), opts).unwrap();
    assert_eq!(transcript.raw_text, "你好。今天天气不错。");
    assert_eq!(transcript.segments.len(), 2);
    assert_eq!(transcript.segments[0].text, "你好。");
    assert_eq!(transcript.segments[1].text, "今天天气不错。");

    engine.transcribe(&ramp(800), options("ja")).unwrap();

    assert_eq!(
        captured_auth.lock().unwrap().as_deref(),
        Some("Bearer sk-dash-secret-value")
    );
    let runs = captured_runs.lock().unwrap();
    assert_eq!(runs.len(), 2);

    let first = &runs[0];
    assert_eq!(first["header"]["action"], "run-task");
    assert_eq!(first["header"]["streaming"], "duplex");
    assert_eq!(first["payload"]["task_group"], "audio");
    assert_eq!(first["payload"]["task"], "asr");
    assert_eq!(first["payload"]["function"], "recognition");
    assert_eq!(
        first["payload"]["model"],
        "qwen-audio-3.1-asr-flash-streaming"
    );
    assert_eq!(first["payload"]["input"], json!({}));

    let params = &first["payload"]["parameters"];
    assert_eq!(params["format"], "pcm");
    assert_eq!(params["sample_rate"], 16_000);
    assert_eq!(params["heartbeat"], json!(true));
    assert_eq!(params["language_hints"], json!(["zh", "tl", "en", "ja"]));
    assert_eq!(
        params["vocabulary"],
        json!({
            "Kelyra": 3,
            "VoiceDeck": 5,
            "Rust": 1
        })
    );

    let second = &runs[1];
    assert_ne!(first["header"]["task_id"], second["header"]["task_id"]);
    assert_eq!(
        second["payload"]["parameters"]["language_hints"],
        json!(["ja"])
    );
    assert!(second["payload"]["parameters"].get("vocabulary").is_none());
}

#[test]
fn auth_failures_startup_errors_and_task_failed_codes_map_without_leaking_secret() {
    let secret_value = "sk-dash-super-secret-never-leak";

    let auth_server = LocalServer::start(|stream| async move {
        #[allow(clippy::result_large_err)]
        let _ = accept_hdr_async(stream, |_req: &Request, _resp: Response| {
            let mut err = ErrorResponse::new(Some(
                json!({
                    "code": "InvalidApiKey",
                    "message": "Invalid API-key provided.",
                    "request_id": "dash-req-401"
                })
                .to_string(),
            ));
            *err.status_mut() = StatusCode::UNAUTHORIZED;
            Err(err)
        })
        .await;
    });

    let engine = make_engine(
        dashscope_catalog_entry(&auth_server.ws_url_with_path("/api-ws/v1/inference")),
        Arc::new(MemorySecretStore::with_secret(
            "dashscope.api_key",
            secret_value,
        )),
        test_config(),
    );
    let err = match engine.start(options("en")) {
        Ok(_) => panic!("401 handshake must fail start"),
        Err(err) => err,
    };
    assert_eq!(err.kind, ErrorKind::AuthenticationFailed);
    assert!(!err.retryable);
    assert!(err.message.contains("InvalidApiKey"), "{err}");
    assert!(
        !err.message.contains(secret_value),
        "secret leaked into error message: {err}"
    );

    let missing_engine = make_engine(
        dashscope_catalog_entry("ws://127.0.0.1:1/api-ws/v1/inference"),
        Arc::new(MemorySecretStore::default()),
        test_config(),
    );
    let err = match missing_engine.start(options("en")) {
        Ok(_) => panic!("missing secret must fail"),
        Err(err) => err,
    };
    assert_eq!(err.kind, ErrorKind::SecretMissing);

    let startup_fail_server = LocalServer::start(|stream| async move {
        let mut ws = accept_async(stream).await.unwrap();
        let start = ws.next().await.unwrap().unwrap();
        let parsed: Value = serde_json::from_str(start.to_text().unwrap()).unwrap();
        let task_id = parsed["header"]["task_id"].as_str().unwrap();
        let failed = json!({
            "header": {
                "task_id": task_id,
                "event": "task-failed",
                "error_code": "AccessDenied",
                "error_message": "Model access denied"
            },
            "payload": {}
        });
        ws.send(Message::Text(failed.to_string().into()))
            .await
            .unwrap();
        let _ = ws.close(None).await;
        while let Some(Ok(_)) = ws.next().await {}
    });
    let engine = make_engine(
        dashscope_catalog_entry(&startup_fail_server.ws_url_with_path("/api-ws/v1/inference")),
        Arc::new(MemorySecretStore::with_secret(
            "dashscope.api_key",
            secret_value,
        )),
        test_config(),
    );
    let err = match engine.start(options("en")) {
        Ok(_) => panic!("task-failed on startup must fail start"),
        Err(err) => err,
    };
    assert_eq!(err.kind, ErrorKind::AuthenticationFailed);
    assert!(!err.retryable);
    assert!(err.message.contains("AccessDenied"), "{err}");

    let stall_start_server = LocalServer::start(|stream| async move {
        let mut ws = accept_async(stream).await.unwrap();
        let _run_task = ws.next().await;
        tokio::time::sleep(Duration::from_secs(5)).await;
    });
    let mut short_connect = test_config();
    short_connect.connect_timeout_ms = 150;
    let engine = make_engine(
        dashscope_catalog_entry(&stall_start_server.ws_url_with_path("/api-ws/v1/inference")),
        Arc::new(MemorySecretStore::with_secret(
            "dashscope.api_key",
            "sk-stall",
        )),
        short_connect,
    );
    let err = match engine.start(options("en")) {
        Ok(_) => panic!("missing task-started must time out"),
        Err(err) => err,
    };
    assert_eq!(err.kind, ErrorKind::Timeout);
    assert!(err.retryable);

    let error_cases = [
        ("Throttling.RateQuota", ErrorKind::RateLimited, true),
        ("InternalError.Timeout", ErrorKind::Timeout, true),
        ("ServiceUnavailable", ErrorKind::AsrEngine, true),
        ("InternalError.Algo", ErrorKind::AsrEngine, true),
        (
            "InternalError.Algo.InvalidParameter",
            ErrorKind::AsrEngine,
            false,
        ),
        ("UNSUPPORTED_FORMAT", ErrorKind::AsrEngine, false),
        ("Arrearage", ErrorKind::AsrEngine, false),
    ];
    for (code, expected_kind, expected_retryable) in error_cases {
        let server = LocalServer::start(move |stream| async move {
            let mut ws = accept_async(stream).await.unwrap();
            let start = ws.next().await.unwrap().unwrap();
            let parsed: Value = serde_json::from_str(start.to_text().unwrap()).unwrap();
            let task_id = parsed["header"]["task_id"].as_str().unwrap().to_owned();
            ws.send(Message::Text(
                task_started_frame(&task_id).to_string().into(),
            ))
            .await
            .unwrap();
            if let Some(Ok(_)) = ws.next().await {
                let failed = json!({
                    "header": {
                        "task_id": task_id,
                        "event": "task-failed",
                        "error_code": code,
                        "error_message": "simulated failure"
                    },
                    "payload": {}
                });
                ws.send(Message::Text(failed.to_string().into()))
                    .await
                    .unwrap();
                let _ = ws.close(None).await;
                while let Some(Ok(_)) = ws.next().await {}
            }
        });
        let engine = make_engine(
            dashscope_catalog_entry(&server.ws_url_with_path("/api-ws/v1/inference")),
            Arc::new(MemorySecretStore::with_secret(
                "dashscope.api_key",
                "sk-code",
            )),
            test_config(),
        );
        let err = engine
            .transcribe(&ramp(1_600), options("en"))
            .expect_err(code);
        assert_eq!(err.kind, expected_kind, "{code}: {err}");
        assert_eq!(err.retryable, expected_retryable, "{code}: {err}");
        assert!(err.message.contains(code), "{code}: {err}");
    }
}
