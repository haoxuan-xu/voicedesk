#[allow(dead_code)]
mod support;

use std::sync::{Arc, Mutex};

use dictation_api::AsrEngine;
use dictation_types::{ErrorKind, Language, Term, TermId, TermKind};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use support::{
    LocalServer, MemorySecretStore, deepgram_catalog_entry, language, make_engine, metadata_frame,
    options, ramp, results_frame, streaming_options, test_config, with_setting,
};
use tokio_tungstenite::accept_hdr_async;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::StatusCode;
use url::Url;

#[test]
fn upgrade_request_sends_token_auth_languages_keyterms_and_audio_params() {
    #[derive(Default)]
    struct Captured {
        auth: Option<String>,
        uris: Vec<String>,
    }

    let captured = Arc::new(Mutex::new(Captured::default()));
    let captured_srv = Arc::clone(&captured);

    let server = LocalServer::start(move |stream| {
        let captured = Arc::clone(&captured_srv);
        async move {
            #[allow(clippy::result_large_err)]
            let mut ws = accept_hdr_async(stream, move |req: &Request, resp: Response| {
                let mut cap = captured.lock().unwrap();
                cap.auth = req
                    .headers()
                    .get("authorization")
                    .and_then(|v| v.to_str().ok())
                    .map(ToOwned::to_owned);
                cap.uris.push(req.uri().to_string());
                Ok(resp)
            })
            .await
            .expect("ws handshake");

            while let Some(Ok(msg)) = ws.next().await {
                if let Message::Text(text) = msg {
                    let ctrl: Value = serde_json::from_str(&text).unwrap();
                    if ctrl["type"] == "CloseStream" {
                        let seg1 = results_frame("Guten Tag", 0.0, 0.6, true, 0.91, &["de"]);
                        let seg2 = results_frame("Kubernetes", 0.6, 0.5, true, 0.97, &["en"]);
                        ws.send(Message::Text(seg1.to_string().into()))
                            .await
                            .unwrap();
                        ws.send(Message::Text(seg2.to_string().into()))
                            .await
                            .unwrap();
                        ws.send(Message::Text(metadata_frame(1.1).to_string().into()))
                            .await
                            .unwrap();
                        break;
                    }
                }
            }
        }
    });

    let model = with_setting(
        deepgram_catalog_entry(&server.ws_url_with_path("/v1/listen")),
        "maxContextChars",
        Some("25"),
    );
    let secrets = Arc::new(MemorySecretStore::with_secret(
        "deepgram.api_key",
        "dg_live_token_999",
    ));
    let engine = make_engine(model, secrets, test_config());

    let mut opts = streaming_options("de+zh-Hans+zh-Hant+fil+en-US");
    opts.per_segment_language = true;

    let mut disabled = Term::new(
        TermId::new("t-disabled"),
        "ShouldNotSend",
        TermKind::Word,
        language("en"),
    )
    .unwrap();
    disabled.enabled = false;

    opts.hotwords = vec![
        Term::new(
            TermId::new("t-1"),
            "Kubernetes",
            TermKind::ExactSpelling,
            language("en"),
        )
        .unwrap(),
        disabled,
        Term::new(
            TermId::new("t-2"),
            "customer service",
            TermKind::Word,
            language("en"),
        )
        .unwrap(),
        Term::new(
            TermId::new("t-dup"),
            "Kubernetes",
            TermKind::ProperNoun,
            language("en"),
        )
        .unwrap(),
        Term::new(
            TermId::new("t-over-budget"),
            "PostgreSQL",
            TermKind::ExactSpelling,
            language("en"),
        )
        .unwrap(),
    ];

    let mut session = engine.start(opts).unwrap();
    session.push_audio(&ramp(1_600)).unwrap();
    let transcript = session.finish().unwrap();

    assert_eq!(transcript.segments.len(), 2);
    assert_eq!(transcript.segments[0].text, "Guten Tag");
    assert_eq!(
        transcript.segments[0].language,
        Some(Language::parse("de").unwrap())
    );
    assert_eq!(transcript.segments[1].text, "Kubernetes");
    assert_eq!(
        transcript.segments[1].language,
        Some(Language::parse("en").unwrap())
    );

    let f32_model = with_setting(
        deepgram_catalog_entry(&server.ws_url_with_path("/v1/listen")),
        "audioFormat",
        Some("pcm_f32le"),
    );
    let f32_engine = make_engine(
        f32_model,
        Arc::new(MemorySecretStore::with_secret(
            "deepgram.api_key",
            "dg_live_token_999",
        )),
        test_config(),
    );
    f32_engine.transcribe(&ramp(800), options("ja")).unwrap();

    let cap = captured.lock().unwrap();
    assert_eq!(cap.auth.as_deref(), Some("Token dg_live_token_999"));
    assert_eq!(cap.uris.len(), 2);

    let url1 = Url::parse(&format!("ws://localhost{}", cap.uris[0])).unwrap();
    let pairs1: Vec<(String, String)> = url1
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    assert!(pairs1.contains(&("model".into(), "nova-3".into())));
    assert!(pairs1.contains(&("encoding".into(), "linear16".into())));
    assert!(pairs1.contains(&("sample_rate".into(), "16000".into())));
    assert!(pairs1.contains(&("channels".into(), "1".into())));
    assert!(pairs1.contains(&("interim_results".into(), "true".into())));
    assert!(pairs1.contains(&("language".into(), "multi".into())));

    let hints1: Vec<&str> = pairs1
        .iter()
        .filter(|(k, _)| k == "language_hint")
        .map(|(_, v)| v.as_str())
        .collect();
    assert_eq!(hints1, vec!["de", "zh", "tl", "en"]);

    let keyterms1: Vec<&str> = pairs1
        .iter()
        .filter(|(k, _)| k == "keyterm")
        .map(|(_, v)| v.as_str())
        .collect();
    assert_eq!(keyterms1, vec!["Kubernetes", "PostgreSQL"]);

    let url2 = Url::parse(&format!("ws://localhost{}", cap.uris[1])).unwrap();
    let pairs2: Vec<(String, String)> = url2
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    assert!(pairs2.contains(&("encoding".into(), "linear32".into())));
    assert!(pairs2.contains(&("language".into(), "ja".into())));
    assert!(!pairs2.iter().any(|(k, _)| k == "interim_results"));
    assert!(!pairs2.iter().any(|(k, _)| k == "language_hint"));
    assert!(!pairs2.iter().any(|(k, _)| k == "keyterm"));
}

#[test]
fn authentication_and_handshake_failures_map_errors_without_leaking_secret() {
    let secret_value = "dg_super_secret_must_never_leak";
    let cases = [
        (
            StatusCode::UNAUTHORIZED,
            json!({
                "err_code": "INVALID_AUTH",
                "err_msg": "Invalid credentials.",
                "request_id": "dg-auth-401"
            }),
            ErrorKind::AuthenticationFailed,
            false,
        ),
        (
            StatusCode::PAYMENT_REQUIRED,
            json!({
                "err_code": "ASR_PAYMENT_REQUIRED",
                "err_msg": "Insufficient credits.",
                "request_id": "dg-pay-402"
            }),
            ErrorKind::AsrEngine,
            false,
        ),
        (
            StatusCode::TOO_MANY_REQUESTS,
            json!({
                "err_code": "TOO_MANY_REQUESTS",
                "err_msg": "Rate limit exceeded.",
                "request_id": "dg-rate-429"
            }),
            ErrorKind::RateLimited,
            true,
        ),
        (
            StatusCode::SERVICE_UNAVAILABLE,
            json!({
                "error_code": "Service Unavailable",
                "err_msg": "Please try again later.",
                "request_id": "dg-503"
            }),
            ErrorKind::AsrEngine,
            true,
        ),
    ];

    for (status, body, expected_kind, expected_retryable) in cases {
        let body_text = body.to_string();
        let server = LocalServer::start(move |stream| {
            let body_text = body_text.clone();
            async move {
                #[allow(clippy::result_large_err)]
                let _ = accept_hdr_async(stream, move |_req: &Request, _resp: Response| {
                    let mut err = ErrorResponse::new(Some(body_text.clone()));
                    *err.status_mut() = status;
                    Err(err)
                })
                .await;
            }
        });

        let secrets = Arc::new(MemorySecretStore::with_secret(
            "deepgram.api_key",
            secret_value,
        ));
        let engine = make_engine(
            deepgram_catalog_entry(&server.ws_url_with_path("/v1/listen")),
            secrets,
            test_config(),
        );

        let err = match engine.start(options("en")) {
            Ok(_) => panic!("HTTP {status} must fail start"),
            Err(err) => err,
        };
        assert_eq!(err.kind, expected_kind, "{status}: {err}");
        assert_eq!(err.retryable, expected_retryable, "{status}: {err}");
        assert!(
            !err.message.contains(secret_value),
            "secret leaked into error message: {err}"
        );
    }

    let engine = make_engine(
        deepgram_catalog_entry("ws://127.0.0.1:1/v1/listen"),
        Arc::new(MemorySecretStore::default()),
        test_config(),
    );
    let err = match engine.start(options("en")) {
        Ok(_) => panic!("missing secret must fail"),
        Err(err) => err,
    };
    assert_eq!(err.kind, ErrorKind::SecretMissing);
}

#[test]
fn formatting_and_term_count_switches_follow_catalog_settings() {
    let captured_uris = Arc::new(Mutex::new(Vec::<String>::new()));
    let captured_srv = Arc::clone(&captured_uris);

    let server = LocalServer::start(move |stream| {
        let captured = Arc::clone(&captured_srv);
        async move {
            #[allow(clippy::result_large_err)]
            let mut ws = accept_hdr_async(stream, move |req: &Request, resp: Response| {
                captured.lock().unwrap().push(req.uri().to_string());
                Ok(resp)
            })
            .await
            .expect("ws handshake");

            while let Some(Ok(msg)) = ws.next().await {
                if let Message::Text(text) = msg
                    && serde_json::from_str::<Value>(&text)
                        .is_ok_and(|ctrl| ctrl["type"] == "CloseStream")
                {
                    let seg = results_frame("Ok.", 0.0, 0.4, true, 0.99, &["en"]);
                    ws.send(Message::Text(seg.to_string().into()))
                        .await
                        .unwrap();
                    ws.send(Message::Text(metadata_frame(0.4).to_string().into()))
                        .await
                        .unwrap();
                    break;
                }
            }
        }
    });

    let base_url = server.ws_url_with_path("/v1/listen");
    let secrets = Arc::new(MemorySecretStore::with_secret(
        "deepgram.api_key",
        "dg-fmt-token",
    ));

    let engine_unset = make_engine(
        deepgram_catalog_entry(&base_url),
        Arc::clone(&secrets) as Arc<dyn dictation_api::SecretStore>,
        test_config(),
    );
    engine_unset.transcribe(&ramp(800), options("en")).unwrap();

    let model_smart = with_setting(
        with_setting(
            deepgram_catalog_entry(&base_url),
            "smartFormat",
            Some("true"),
        ),
        "maxContextTerms",
        Some("2"),
    );
    let engine_smart = make_engine(
        model_smart,
        Arc::clone(&secrets) as Arc<dyn dictation_api::SecretStore>,
        test_config(),
    );
    let mut opts_terms = options("en");
    opts_terms.hotwords = ["alpha", "beta", "gamma", "delta"]
        .into_iter()
        .enumerate()
        .map(|(i, word)| {
            Term::new(
                TermId::new(format!("term-{i}")),
                word,
                TermKind::Word,
                language("en"),
            )
            .unwrap()
        })
        .collect();
    engine_smart.transcribe(&ramp(800), opts_terms).unwrap();

    let model_punct = with_setting(
        with_setting(deepgram_catalog_entry(&base_url), "punctuate", Some("true")),
        "smartFormat",
        Some("false"),
    );
    let engine_punct = make_engine(model_punct, secrets, test_config());
    engine_punct.transcribe(&ramp(800), options("en")).unwrap();

    let uris = captured_uris.lock().unwrap();
    assert_eq!(uris.len(), 3);

    let pairs = |uri: &str| -> Vec<(String, String)> {
        Url::parse(&format!("ws://localhost{uri}"))
            .unwrap()
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect()
    };

    let p0 = pairs(&uris[0]);
    assert!(!p0.iter().any(|(k, _)| k == "punctuate"));
    assert!(!p0.iter().any(|(k, _)| k == "smart_format"));

    let p1 = pairs(&uris[1]);
    assert!(p1.contains(&("smart_format".into(), "true".into())));
    assert!(!p1.iter().any(|(k, _)| k == "punctuate"));
    let keyterms1: Vec<&str> = p1
        .iter()
        .filter(|(k, _)| k == "keyterm")
        .map(|(_, v)| v.as_str())
        .collect();
    assert_eq!(keyterms1, vec!["alpha", "beta"]);

    let p2 = pairs(&uris[2]);
    assert!(p2.contains(&("punctuate".into(), "true".into())));
    assert!(p2.contains(&("smart_format".into(), "false".into())));
}
