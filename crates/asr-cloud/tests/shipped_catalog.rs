#[allow(dead_code)]
mod support;

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::{Arc, Mutex};

use asr_cloud::{ProtocolKind, parse_model_spec, validate_provider};
use dictation_api::AsrEngine;
use dictation_types::{ModelKind, PlatformTarget, Term, TermId, TermKind};
use futures_util::{SinkExt, StreamExt};
use model_store::ModelCatalog;
use serde_json::{Value, json};
use support::{
    LocalServer, MemorySecretStore, language, make_engine, metadata_frame, options, ramp,
    results_frame, task_finished_frame, task_started_frame, test_config, with_setting,
};
use tokio_tungstenite::accept_hdr_async;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::StatusCode;
use url::Url;

fn shipped_catalog() -> ModelCatalog {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../model-catalog.json");
    ModelCatalog::load(&path).expect("the shipped catalog is valid")
}

#[test]
fn every_shipped_cloud_asr_provider_parses_and_supports_all_desktop_platforms() {
    let catalog = shipped_catalog();
    let required_platforms = [
        PlatformTarget::MacosArm64,
        PlatformTarget::MacosX64,
        PlatformTarget::WindowsX64,
        PlatformTarget::WindowsArm64,
        PlatformTarget::LinuxX64,
        PlatformTarget::LinuxArm64,
    ];

    assert!(
        !catalog
            .entries()
            .iter()
            .any(|entry| entry.kind == ModelKind::Asr && entry.runs_in_cloud),
        "shipped catalog must not hardcode individual cloud ASR models under models"
    );

    let mut protocols = BTreeSet::new();
    let mut secret_keys = BTreeSet::new();

    for provider in catalog.cloud_asr_providers() {
        for platform in required_platforms {
            assert!(
                provider.supported_platforms.contains(&platform),
                "cloud provider {} must list desktop platform {}",
                provider.id,
                platform
            );
        }
        let spec = validate_provider(provider).unwrap_or_else(|err| {
            panic!("cloud provider {} failed spec check: {err}", provider.id)
        });
        assert!(!spec.caps.operates_locally, "{}", provider.id);
        assert!(spec.endpoint.starts_with("wss://"), "{}", provider.id);
        protocols.insert(spec.protocol.as_str());
        for key in provider.all_secret_keys() {
            assert!(
                secret_keys.insert(key.to_owned()),
                "duplicate secretKey '{key}' across shipped cloud providers",
            );
        }

        assert!(
            !provider.preset_models.is_empty(),
            "cloud provider {} should list preset models",
            provider.id
        );
        let region_id = provider.regions.first().map(|r| r.id.as_str());
        for preset in &provider.preset_models {
            let descriptor = provider
                .to_model_descriptor(preset, region_id, None)
                .unwrap_or_else(|err| {
                    panic!(
                        "cloud provider {} preset '{preset}' failed descriptor build: {err}",
                        provider.id
                    )
                });
            parse_model_spec(&descriptor).unwrap();
        }
        let custom = provider
            .to_model_descriptor("custom-remote-model", region_id, None)
            .unwrap();
        assert_eq!(
            parse_model_spec(&custom).unwrap().remote_model,
            "custom-remote-model"
        );
    }

    assert!(
        catalog.cloud_asr_providers().len() >= 3,
        "expected at least three cloud ASR providers"
    );
    assert_eq!(
        protocols,
        BTreeSet::from([
            ProtocolKind::TokenStreamWs.as_str(),
            ProtocolKind::QueryStreamWs.as_str(),
            ProtocolKind::TaskDuplexWs.as_str(),
        ])
    );
}

#[test]
fn shipped_query_stream_provider_requests_punctuation_or_smart_format() {
    let catalog = shipped_catalog();
    let provider = catalog
        .cloud_asr_providers()
        .iter()
        .find(|entry| entry.protocol == ProtocolKind::QueryStreamWs.as_str())
        .expect("shipped catalog has a query-stream-ws ASR provider");
    let entry = provider
        .to_model_descriptor(&provider.preset_models[0], None, None)
        .unwrap();
    let secret_key = provider.secret_key.clone();

    let captured_uri = Arc::new(Mutex::new(None::<String>));
    let captured_srv = Arc::clone(&captured_uri);

    let server = LocalServer::start(move |stream| {
        let captured = Arc::clone(&captured_srv);
        async move {
            #[allow(clippy::result_large_err)]
            let mut ws = accept_hdr_async(stream, move |req: &Request, resp: Response| {
                *captured.lock().unwrap() = Some(req.uri().to_string());
                Ok(resp)
            })
            .await
            .expect("ws handshake");

            while let Some(Ok(msg)) = ws.next().await {
                if let Message::Text(text) = msg
                    && serde_json::from_str::<Value>(&text)
                        .is_ok_and(|ctrl| ctrl["type"] == "CloseStream")
                {
                    let seg = results_frame("Hello, world.", 0.0, 0.8, true, 0.99, &["en"]);
                    ws.send(Message::Text(seg.to_string().into()))
                        .await
                        .unwrap();
                    ws.send(Message::Text(metadata_frame(0.8).to_string().into()))
                        .await
                        .unwrap();
                    break;
                }
            }
        }
    });

    let model = with_setting(
        entry,
        "endpoint",
        Some(&server.ws_url_with_path("/v1/listen")),
    );
    let engine = make_engine(
        model,
        Arc::new(MemorySecretStore::with_secret(&secret_key, "test-token")),
        test_config(),
    );

    let transcript = engine.transcribe(&ramp(800), options("en")).unwrap();
    assert_eq!(transcript.raw_text, "Hello, world.");

    let uri = captured_uri
        .lock()
        .unwrap()
        .clone()
        .expect("server received upgrade request");
    let parsed = Url::parse(&format!("ws://localhost{uri}")).unwrap();
    let pairs: Vec<(String, String)> = parsed
        .query_pairs()
        .map(|(k, v)| (k.into_owned(), v.into_owned()))
        .collect();
    let enables_formatting = pairs.contains(&("smart_format".into(), "true".into()))
        || pairs.contains(&("punctuate".into(), "true".into()));
    assert!(
        enables_formatting,
        "shipped query-stream-ws provider must enable punctuation or smart_format in connect URL, got: {uri}"
    );
}

#[test]
fn shipped_query_stream_provider_caps_large_dictionary_within_keyterm_limit() {
    let catalog = shipped_catalog();
    let provider = catalog
        .cloud_asr_providers()
        .iter()
        .find(|entry| entry.protocol == ProtocolKind::QueryStreamWs.as_str())
        .expect("shipped catalog has a query-stream-ws ASR provider");
    let entry = provider
        .to_model_descriptor(&provider.preset_models[0], None, None)
        .unwrap();
    let secret_key = provider.secret_key.clone();

    let captured_keyterms = Arc::new(Mutex::new(Vec::<String>::new()));
    let captured_srv = Arc::clone(&captured_keyterms);

    let server = LocalServer::start(move |stream| {
        let captured = Arc::clone(&captured_srv);
        async move {
            #[allow(clippy::result_large_err)]
            let accepted = accept_hdr_async(stream, move |req: &Request, resp: Response| {
                let parsed = Url::parse(&format!("ws://localhost{}", req.uri())).unwrap();
                let terms: Vec<String> = parsed
                    .query_pairs()
                    .filter(|(k, _)| k == "keyterm")
                    .map(|(_, v)| v.into_owned())
                    .collect();
                let approx_tokens: usize = terms
                    .iter()
                    .map(|term| term.split_whitespace().count().max(1))
                    .sum();
                let total_chars: usize = terms.iter().map(|term| term.chars().count()).sum();
                if terms.len() > 100 || approx_tokens > 500 || total_chars > 500 {
                    let mut err = ErrorResponse::new(Some(
                        json!({
                            "err_code": "INVALID_QUERY_PARAMETER",
                            "err_msg": "Keyterm limit exceeded. The maximum number of tokens across all keyterms is 500."
                        })
                        .to_string(),
                    ));
                    *err.status_mut() = StatusCode::BAD_REQUEST;
                    return Err(err);
                }
                *captured.lock().unwrap() = terms;
                Ok(resp)
            })
            .await;

            let Ok(mut ws) = accepted else {
                return;
            };
            while let Some(Ok(msg)) = ws.next().await {
                if let Message::Text(text) = msg
                    && serde_json::from_str::<Value>(&text)
                        .is_ok_and(|ctrl| ctrl["type"] == "CloseStream")
                {
                    let seg = results_frame("Accepted.", 0.0, 0.5, true, 0.99, &["en"]);
                    ws.send(Message::Text(seg.to_string().into()))
                        .await
                        .unwrap();
                    ws.send(Message::Text(metadata_frame(0.5).to_string().into()))
                        .await
                        .unwrap();
                    break;
                }
            }
        }
    });

    let model = with_setting(
        entry,
        "endpoint",
        Some(&server.ws_url_with_path("/v1/listen")),
    );
    let engine = make_engine(
        model,
        Arc::new(MemorySecretStore::with_secret(&secret_key, "test-token")),
        test_config(),
    );

    let mut opts = options("en");
    opts.hotwords = (0..180)
        .map(|i| {
            Term::new(
                TermId::new(format!("t-{i}")),
                format!("domain phrase number {i} extra token"),
                TermKind::Word,
                language("en"),
            )
            .unwrap()
        })
        .collect();

    let transcript = engine
        .transcribe(&ramp(800), opts)
        .expect("large dictionary must be bounded before opening query-stream-ws");
    assert_eq!(transcript.raw_text, "Accepted.");

    let sent = captured_keyterms.lock().unwrap();
    assert!(!sent.is_empty(), "some keyterms should still be forwarded");
    assert!(sent.len() <= 100, "too many keyterms sent: {}", sent.len());
    let total_chars: usize = sent.iter().map(|term| term.chars().count()).sum();
    assert!(
        total_chars <= 500,
        "total keyterm chars exceeded budget: {total_chars}"
    );
}

#[test]
fn shipped_task_duplex_provider_exposes_regions_under_one_provider_with_isolated_region_secrets() {
    let catalog = shipped_catalog();
    let providers: Vec<_> = catalog
        .cloud_asr_providers()
        .iter()
        .filter(|entry| entry.protocol == ProtocolKind::TaskDuplexWs.as_str())
        .collect();
    assert_eq!(
        providers.len(),
        1,
        "regional endpoints belong under one provider rather than duplicate provider entries"
    );
    let provider = providers[0];
    assert!(
        provider.regions.len() >= 2,
        "task-duplex-ws provider must declare multiple selectable regions"
    );
    let first_region = &provider.regions[0];
    let second_region = &provider.regions[1];
    assert_ne!(first_region.endpoint, second_region.endpoint);

    let first_model = provider
        .to_model_descriptor(&provider.preset_models[0], Some(&first_region.id), None)
        .unwrap();
    let second_model = provider
        .to_model_descriptor(&provider.preset_models[0], Some(&second_region.id), None)
        .unwrap();
    let first_key = first_model.engine_setting("secretKey").unwrap().to_owned();
    let second_key = second_model.engine_setting("secretKey").unwrap().to_owned();
    assert_ne!(
        first_key, second_key,
        "regional accounts under this provider must store isolated API keys"
    );

    let server = LocalServer::start(|stream| async move {
        let mut route_tag = String::new();
        #[allow(clippy::result_large_err)]
        let accepted = accept_hdr_async(stream, |req: &Request, resp: Response| {
            let auth = req
                .headers()
                .get("authorization")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("");
            let expected = match req.uri().path() {
                "/r1" => {
                    route_tag = "r1".to_owned();
                    "Bearer key-r1"
                }
                "/r2" => {
                    route_tag = "r2".to_owned();
                    "Bearer key-r2"
                }
                _ => "",
            };
            if auth != expected {
                let mut err = ErrorResponse::new(Some(
                    json!({
                        "code": "InvalidApiKey",
                        "message": "Invalid API-key provided."
                    })
                    .to_string(),
                ));
                *err.status_mut() = StatusCode::UNAUTHORIZED;
                return Err(err);
            }
            Ok(resp)
        })
        .await;

        let Ok(mut ws) = accepted else {
            return;
        };
        let Some(Ok(Message::Text(first))) = ws.next().await else {
            return;
        };
        let run_task: Value = serde_json::from_str(&first).unwrap();
        let task_id = run_task["header"]["task_id"].as_str().unwrap().to_owned();
        ws.send(Message::Text(
            task_started_frame(&task_id).to_string().into(),
        ))
        .await
        .unwrap();

        while let Some(Ok(msg)) = ws.next().await {
            if let Message::Text(text) = msg
                && serde_json::from_str::<Value>(&text)
                    .is_ok_and(|ctrl| ctrl["header"]["action"] == "finish-task")
            {
                let result = json!({
                    "header": {
                        "task_id": task_id,
                        "event": "result-generated",
                        "attributes": {}
                    },
                    "payload": {
                        "output": {
                            "sentence": {
                                "sentence_id": 1,
                                "begin_time": 0,
                                "end_time": 500,
                                "text": format!("ok-{route_tag}"),
                                "sentence_end": true,
                                "words": []
                            }
                        }
                    }
                });
                ws.send(Message::Text(result.to_string().into()))
                    .await
                    .unwrap();
                ws.send(Message::Text(
                    task_finished_frame(&task_id, json!({"duration": 1}))
                        .to_string()
                        .into(),
                ))
                .await
                .unwrap();
                break;
            }
        }
    });

    let store = Arc::new(MemorySecretStore::default());
    dictation_api::SecretStore::set_secret(
        store.as_ref(),
        &first_key,
        dictation_types::SecretString::new("key-r1"),
    )
    .unwrap();
    dictation_api::SecretStore::set_secret(
        store.as_ref(),
        &second_key,
        dictation_types::SecretString::new("key-r2"),
    )
    .unwrap();
    let engine_one = make_engine(
        with_setting(
            first_model,
            "endpoint",
            Some(&server.ws_url_with_path("/r1")),
        ),
        Arc::clone(&store) as Arc<dyn dictation_api::SecretStore>,
        test_config(),
    );
    let engine_two = make_engine(
        with_setting(
            second_model,
            "endpoint",
            Some(&server.ws_url_with_path("/r2")),
        ),
        store,
        test_config(),
    );

    assert_eq!(
        engine_one
            .transcribe(&ramp(800), options("en"))
            .unwrap()
            .raw_text,
        "ok-r1"
    );
    assert_eq!(
        engine_two
            .transcribe(&ramp(800), options("en"))
            .unwrap()
            .raw_text,
        "ok-r2"
    );
}
