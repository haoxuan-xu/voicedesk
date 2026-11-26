#[allow(dead_code)]
mod support;

use std::sync::{Arc, Mutex};

use dictation_api::{AsrEngine, SecretStore};
use dictation_types::{
    AppError, AppResult, ErrorKind, Language, SecretString, Term, TermId, TermKind,
};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use support::{
    LocalServer, MemorySecretStore, language, make_engine, options, ramp, sample_catalog_entry,
    test_config, with_setting,
};
use tokio_tungstenite::accept_hdr_async;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::StatusCode;

#[test]
fn start_message_sends_bearer_auth_languages_and_enabled_dictionary_terms() {
    let captured_auth = Arc::new(Mutex::new(None::<String>));
    let captured_start = Arc::new(Mutex::new(None::<Value>));

    let auth_srv = Arc::clone(&captured_auth);
    let start_srv = Arc::clone(&captured_start);

    let server = LocalServer::start(move |stream| {
        let auth_srv = Arc::clone(&auth_srv);
        let start_srv = Arc::clone(&start_srv);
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
            *start_srv.lock().unwrap() = Some(parsed);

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
                            ws.send(Message::Text(
                                json!({
                                    "tokens": [
                                        {"text": "Guten ", "start_ms": 0, "end_ms": 300, "confidence": 0.9, "is_final": true, "language": "de"},
                                        {"text": "Tag", "start_ms": 300, "end_ms": 500, "confidence": 0.8, "is_final": true, "language": "de"},
                                        {"text": " ", "start_ms": 500, "end_ms": 520, "confidence": 0.95, "is_final": true, "language": "en"},
                                        {"text": "Kubernetes", "start_ms": 520, "end_ms": 900, "confidence": 0.97, "is_final": true, "language": "en"},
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

    let model = with_setting(
        sample_catalog_entry(&server.ws_url()),
        "languageHintsStrict",
        Some("false"),
    );
    let secrets = Arc::new(MemorySecretStore::with_secret(
        "soniox.api_key",
        "snx_live_secret_value",
    ));
    let engine = make_engine(model, secrets, test_config());

    let mut opts = options("de+zh-Hans+zh-Hant+fil+en-US");
    opts.per_segment_language = true;

    let mut disabled = Term::new(
        TermId::new("t-disabled"),
        "ShouldNotSend",
        TermKind::Word,
        language("en"),
    )
    .unwrap();
    disabled.enabled = false;

    let dup = Term::new(
        TermId::new("t-dup"),
        "Kubernetes",
        TermKind::ProperNoun,
        language("en"),
    )
    .unwrap();

    opts.hotwords = vec![
        Term::new(
            TermId::new("t-1"),
            "Kubernetes",
            TermKind::ExactSpelling,
            language("en"),
        )
        .unwrap()
        .with_aliases(["kuber netes"]),
        disabled,
        Term::new(
            TermId::new("t-2"),
            "PostgreSQL",
            TermKind::ExactSpelling,
            language("en"),
        )
        .unwrap(),
        dup,
    ];

    let transcript = engine.transcribe(&ramp(1_600), opts).expect("transcribe");

    assert_eq!(
        captured_auth.lock().unwrap().as_deref(),
        Some("Bearer snx_live_secret_value")
    );

    let start = captured_start.lock().unwrap().clone().expect("start json");
    assert!(
        start.get("api_key").is_none(),
        "deprecated api_key field must not be sent in the start message"
    );
    assert_eq!(start["model"], "stt-rt-v6");
    assert_eq!(start["audio_format"], "pcm_s16le");
    assert_eq!(start["sample_rate"], 16_000);
    assert_eq!(start["num_channels"], 1);
    assert_eq!(start["language_hints"], json!(["de", "zh", "tl", "en"]));
    assert_eq!(start["language_hints_strict"], json!(false));
    assert_eq!(start["enable_language_identification"], json!(true));
    assert_eq!(
        start["context"],
        json!({"terms": ["Kubernetes", "PostgreSQL"]})
    );

    assert_eq!(transcript.raw_text, "Guten Tag Kubernetes");
    assert_eq!(transcript.segments.len(), 2);
    assert_eq!(transcript.segments[0].text, "Guten Tag");
    assert_eq!(
        transcript.segments[0].language,
        Some(Language::parse("de").unwrap())
    );
    assert_eq!(transcript.segments[1].text, " Kubernetes");
    assert_eq!(
        transcript.segments[1].language,
        Some(Language::parse("en").unwrap())
    );
}

#[test]
fn omits_context_when_no_enabled_terms_and_respects_max_context_chars() {
    let captured = Arc::new(Mutex::new(Vec::<Value>::new()));
    let captured_srv = Arc::clone(&captured);

    let server = LocalServer::start(move |stream| {
        let captured = Arc::clone(&captured_srv);
        async move {
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            let start = ws.next().await.unwrap().unwrap();
            captured
                .lock()
                .unwrap()
                .push(serde_json::from_str(start.to_text().unwrap()).unwrap());
            while let Some(Ok(msg)) = ws.next().await {
                if let Message::Text(t) = msg
                    && !t.is_empty()
                {
                    ws.send(Message::Text(
                        json!({"tokens": [{"text": "<fin>", "is_final": true}], "finished": true})
                            .to_string()
                            .into(),
                    ))
                    .await
                    .unwrap();
                    break;
                }
            }
        }
    });

    let model = with_setting(
        sample_catalog_entry(&server.ws_url()),
        "maxContextChars",
        Some("10"),
    );
    let secrets = Arc::new(MemorySecretStore::with_secret("soniox.api_key", "sk-ctx"));
    let engine = make_engine(model, secrets, test_config());

    engine.transcribe(&ramp(800), options("ja")).unwrap();

    let mut opts = options("ja");
    opts.hotwords = vec![
        Term::new(TermId::new("1"), "alpha", TermKind::Word, language("en")).unwrap(),
        Term::new(
            TermId::new("2"),
            "toolongword",
            TermKind::Word,
            language("en"),
        )
        .unwrap(),
        Term::new(TermId::new("3"), "beta", TermKind::Word, language("en")).unwrap(),
    ];
    engine.transcribe(&ramp(800), opts).unwrap();

    let starts = captured.lock().unwrap();
    assert_eq!(starts.len(), 2);
    assert!(starts[0].get("context").is_none());
    assert!(starts[0].get("enable_language_identification").is_none());
    assert_eq!(starts[0]["language_hints"], json!(["ja"]));
    assert_eq!(starts[1]["context"], json!({"terms": ["alpha", "beta"]}));
}

#[test]
fn authentication_failure_frame_after_handshake_surfaces_error_without_leaking_secret() {
    let secret_value = "snx_super_secret_must_never_leak";
    let server = LocalServer::start(|stream| async move {
        let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
        let _start = ws.next().await.unwrap().unwrap();
        let err_frame = json!({
            "tokens": [],
            "error_code": 401,
            "error_type": "unauthenticated",
            "error_message": "Incorrect API key provided.",
            "request_id": "req-auth-401"
        });
        ws.send(Message::Text(err_frame.to_string().into()))
            .await
            .unwrap();
        let _ = ws.close(None).await;
        while let Some(Ok(_)) = ws.next().await {}
    });

    let secrets = Arc::new(MemorySecretStore::with_secret(
        "soniox.api_key",
        secret_value,
    ));
    let engine = make_engine(
        sample_catalog_entry(&server.ws_url()),
        secrets,
        test_config(),
    );

    let err = engine
        .transcribe(&ramp(1_600), options("en"))
        .expect_err("auth error frame must fail transcription");
    assert_eq!(err.kind, ErrorKind::AuthenticationFailed);
    assert!(!err.retryable);
    assert!(err.message.contains("unauthenticated"), "{err}");
    assert!(err.message.contains("req-auth-401"), "{err}");
    assert!(
        !err.message.contains(secret_value),
        "secret leaked into error message: {err}"
    );
}

#[test]
fn http_handshake_rejection_fails_start_with_mapped_error() {
    let server = LocalServer::start(|stream| async move {
        #[allow(clippy::result_large_err)]
        let _ = accept_hdr_async(stream, |_req: &Request, _resp: Response| {
            let mut err = ErrorResponse::new(Some("unauthorized".to_owned()));
            *err.status_mut() = StatusCode::UNAUTHORIZED;
            Err(err)
        })
        .await;
    });

    let secrets = Arc::new(MemorySecretStore::with_secret("soniox.api_key", "bad-key"));
    let engine = make_engine(
        sample_catalog_entry(&server.ws_url()),
        secrets,
        test_config(),
    );

    let err = match engine.start(options("en")) {
        Ok(_) => panic!("401 handshake must fail start"),
        Err(err) => err,
    };
    assert_eq!(err.kind, ErrorKind::AuthenticationFailed);
    assert!(!err.retryable);
    assert!(err.message.contains("401"), "{err}");
}

#[test]
fn missing_empty_and_failing_secret_store_prevent_connecting() {
    let empty_store = Arc::new(MemorySecretStore::default());
    let engine = make_engine(
        sample_catalog_entry("ws://127.0.0.1:1/unused"),
        empty_store,
        test_config(),
    );
    let err = match engine.start(options("en")) {
        Ok(_) => panic!("missing secret must fail"),
        Err(err) => err,
    };
    assert_eq!(err.kind, ErrorKind::SecretMissing);

    let blank_store = Arc::new(MemorySecretStore::with_secret("soniox.api_key", "   "));
    let engine = make_engine(
        sample_catalog_entry("ws://127.0.0.1:1/unused"),
        blank_store,
        test_config(),
    );
    let err = match engine.start(options("en")) {
        Ok(_) => panic!("blank secret must fail"),
        Err(err) => err,
    };
    assert_eq!(err.kind, ErrorKind::SecretMissing);

    struct BrokenSecretStore;
    impl SecretStore for BrokenSecretStore {
        fn get_secret(&self, _key: &str) -> AppResult<Option<SecretString>> {
            Err(AppError::secret("keychain locked"))
        }
        fn set_secret(&self, _key: &str, _secret: SecretString) -> AppResult<()> {
            Ok(())
        }
        fn delete_secret(&self, _key: &str) -> AppResult<bool> {
            Ok(false)
        }
    }

    let engine = make_engine(
        sample_catalog_entry("ws://127.0.0.1:1/unused"),
        Arc::new(BrokenSecretStore),
        test_config(),
    );
    let err = match engine.start(options("en")) {
        Ok(_) => panic!("store error must propagate"),
        Err(err) => err,
    };
    assert_eq!(err.kind, ErrorKind::SecretStore);
    assert!(err.message.contains("keychain locked"));
}

#[test]
fn server_error_types_map_to_expected_error_kinds_and_retryability() {
    let cases = [
        (429, "limit_exceeded", ErrorKind::RateLimited, true),
        (408, "request_timeout", ErrorKind::Timeout, true),
        (503, "service_unavailable", ErrorKind::AsrEngine, true),
        (400, "invalid_request", ErrorKind::AsrEngine, false),
    ];

    for (code, error_type, expected_kind, expected_retryable) in cases {
        let server = LocalServer::start(move |stream| async move {
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            let _start = ws.next().await;
            let frame = json!({
                "tokens": [],
                "error_code": code,
                "error_type": error_type,
                "error_message": "simulated server failure"
            });
            ws.send(Message::Text(frame.to_string().into()))
                .await
                .unwrap();
            let _ = ws.close(None).await;
            while let Some(Ok(_)) = ws.next().await {}
        });

        let secrets = Arc::new(MemorySecretStore::with_secret("soniox.api_key", "sk-err"));
        let engine = make_engine(
            sample_catalog_entry(&server.ws_url()),
            secrets,
            test_config(),
        );
        let err = engine
            .transcribe(&ramp(1_600), options("en"))
            .expect_err(error_type);
        assert_eq!(err.kind, expected_kind, "{error_type}: {err}");
        assert_eq!(err.retryable, expected_retryable, "{error_type}: {err}");
    }
}

#[test]
fn unsupported_languages_and_mixing_are_refused_before_connecting() {
    let model = with_setting(
        sample_catalog_entry("ws://127.0.0.1:1/unused"),
        "languageMixing",
        Some("one"),
    );
    let secrets = Arc::new(MemorySecretStore::with_secret(
        "soniox.api_key",
        "sk-unused",
    ));
    let engine = make_engine(model, secrets, test_config());

    let err = match engine.start(options("sw")) {
        Ok(_) => panic!("unsupported language must be rejected"),
        Err(err) => err,
    };
    assert_eq!(err.kind, ErrorKind::Unsupported);

    let err = match engine.start(options("en+es")) {
        Ok(_) => panic!("unsupported mixing must be rejected"),
        Err(err) => err,
    };
    assert_eq!(err.kind, ErrorKind::Unsupported);

    let mut wrong_model = options("en");
    wrong_model.model_id = Some(dictation_types::ModelId::new("some-other-model"));
    let err = match engine.start(wrong_model) {
        Ok(_) => panic!("mismatched model_id must be rejected"),
        Err(err) => err,
    };
    assert_eq!(err.kind, ErrorKind::Validation);
}
