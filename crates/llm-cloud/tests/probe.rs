mod support;

use std::net::TcpListener;
use std::thread;
use std::time::{Duration, Instant};

use dictation_types::{CancelToken, SecretString};
use llm_cloud::{
    CloudLlmConfig, ConnectionTestFailure, ConnectionTestOutcome, ConnectionTestRequest,
    test_connection,
};
use serde_json::json;
use support::{FakeHttpServer, ScriptedReply};

fn probe_config(probe_timeout_ms: u64) -> CloudLlmConfig {
    CloudLlmConfig {
        connect_timeout_ms: 5_000,
        read_timeout_ms: 5_000,
        max_retries: 2,
        retry_base_delay_ms: 20,
        retry_max_delay_ms: 80,
        probe_timeout_ms,
    }
}

#[test]
fn probe_matches_normal_request_shape_without_max_tokens_and_forwards_reasoning_effort() {
    let server = FakeHttpServer::start(vec![
        ScriptedReply::ok_json(
            json!({
                "choices": [{
                    "index": 0,
                    "message": { "role": "assistant", "content": "OK" },
                    "finish_reason": "stop"
                }]
            })
            .to_string(),
        ),
        ScriptedReply::ok_json(
            json!({
                "choices": [{
                    "index": 0,
                    "message": { "role": "assistant", "content": "OK" },
                    "finish_reason": "stop"
                }]
            })
            .to_string(),
        ),
    ]);
    let config = probe_config(2_000);

    let outcome = test_connection(
        &ConnectionTestRequest {
            endpoint: server.root_url(),
            remote_model: "local-model".to_owned(),
            credential: None,
            reasoning_effort: None,
        },
        &config,
        &CancelToken::new(),
    );
    match outcome {
        ConnectionTestOutcome::Ok { endpoint, .. } => assert_eq!(endpoint, server.endpoint()),
        other => panic!("expected Ok outcome, got {other:?}"),
    }

    let outcome = test_connection(
        &ConnectionTestRequest {
            endpoint: server.base_url(),
            remote_model: "cloud-model".to_owned(),
            credential: Some(SecretString::new("sk-probe-key")),
            reasoning_effort: Some("none".to_owned()),
        },
        &config,
        &CancelToken::new(),
    );
    assert!(matches!(outcome, ConnectionTestOutcome::Ok { .. }));

    let requests = server.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].path, "/v1/chat/completions");
    assert!(!requests[0].headers.contains_key("authorization"));
    assert!(requests[0].json_body().get("max_tokens").is_none());
    assert!(requests[0].json_body().get("reasoning_effort").is_none());
    assert_eq!(requests[0].json_body()["stream"], false);

    assert_eq!(requests[1].path, "/v1/chat/completions");
    assert_eq!(
        requests[1].headers.get("authorization").map(String::as_str),
        Some("Bearer sk-probe-key")
    );
    assert!(requests[1].json_body().get("max_tokens").is_none());
    assert_eq!(requests[1].json_body()["reasoning_effort"], "none");
}

#[test]
fn probe_classifies_http_errors_separating_unsupported_params_from_missing_models() {
    let config = probe_config(200);

    let invalid = test_connection(
        &ConnectionTestRequest {
            endpoint: "not-a-url".to_owned(),
            remote_model: "m".to_owned(),
            credential: None,
            reasoning_effort: None,
        },
        &config,
        &CancelToken::new(),
    );
    assert!(matches!(
        invalid,
        ConnectionTestOutcome::Err {
            kind: ConnectionTestFailure::InvalidEndpoint,
            ..
        }
    ));

    let closed_port = {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    let closed_config = probe_config(5_000);
    let closed = test_connection(
        &ConnectionTestRequest {
            endpoint: format!("http://127.0.0.1:{closed_port}/v1"),
            remote_model: "m".to_owned(),
            credential: None,
            reasoning_effort: None,
        },
        &closed_config,
        &CancelToken::new(),
    );
    assert!(matches!(
        closed,
        ConnectionTestOutcome::Err {
            kind: ConnectionTestFailure::Unreachable,
            ..
        }
    ));

    let cases = [
        (
            "401 unauthorized",
            ScriptedReply::error_json(
                401,
                json!({ "error": { "message": "Incorrect API key", "code": "invalid_api_key" } })
                    .to_string(),
            ),
            ConnectionTestFailure::AuthenticationFailed,
            None,
        ),
        (
            "403 forbidden",
            ScriptedReply::error_json(403, json!({ "error": { "message": "Denied" } }).to_string()),
            ConnectionTestFailure::AuthenticationFailed,
            None,
        ),
        (
            "400 API_KEY_INVALID in array envelope",
            ScriptedReply::error_json(
                400,
                json!([{ "error": { "code": 400, "message": "API key not valid.", "status": "INVALID_ARGUMENT" } }])
                    .to_string(),
            ),
            ConnectionTestFailure::AuthenticationFailed,
            None,
        ),
        (
            "404 model_not_found",
            ScriptedReply::error_json(
                404,
                json!({ "error": { "message": "The model `ghost` does not exist", "code": "model_not_found" } })
                    .to_string(),
            ),
            ConnectionTestFailure::ModelNotFound,
            None,
        ),
        (
            "400 model not exist",
            ScriptedReply::error_json(
                400,
                json!({ "error": { "message": "Model Not Exist", "type": "invalid_request_error" } })
                    .to_string(),
            ),
            ConnectionTestFailure::ModelNotFound,
            None,
        ),
        (
            "404 array envelope model not found",
            ScriptedReply::error_json(
                404,
                json!([{ "error": { "code": 404, "message": "models/missing is not found", "status": "NOT_FOUND" } }])
                    .to_string(),
            ),
            ConnectionTestFailure::ModelNotFound,
            None,
        ),
        (
            "404 local service model pull hint",
            ScriptedReply::error_json(
                404,
                json!({ "error": { "message": "model \"missing\" not found, try pulling it first" } })
                    .to_string(),
            ),
            ConnectionTestFailure::ModelNotFound,
            None,
        ),
        (
            "400 no models loaded",
            ScriptedReply::error_json(400, json!({ "error": "No models loaded" }).to_string()),
            ConnectionTestFailure::ModelNotFound,
            None,
        ),
        (
            "400 unsupported reasoning_effort parameter mentioning model",
            ScriptedReply::error_json(
                400,
                json!({
                    "error": {
                        "message": "Unsupported parameter: 'reasoning_effort' is not supported with this model.",
                        "type": "invalid_request_error",
                        "param": "reasoning_effort",
                        "code": "unsupported_parameter"
                    }
                })
                .to_string(),
            ),
            ConnectionTestFailure::ServiceError,
            Some("Unsupported parameter: 'reasoning_effort' is not supported with this model."),
        ),
        (
            "400 unavailable parameter mentioning model without error code",
            ScriptedReply::error_json(
                400,
                json!({
                    "error": {
                        "message": "The parameter 'max_tokens' is not available for this model.",
                        "type": "invalid_request_error"
                    }
                })
                .to_string(),
            ),
            ConnectionTestFailure::ServiceError,
            Some("The parameter 'max_tokens' is not available for this model."),
        ),
        (
            "404 wrong endpoint HTML page",
            ScriptedReply::raw(404, "text/html", "<html><body>404 Not Found</body></html>"),
            ConnectionTestFailure::Unreachable,
            None,
        ),
        (
            "405 method not allowed",
            ScriptedReply::raw(405, "text/plain", "Method Not Allowed"),
            ConnectionTestFailure::Unreachable,
            None,
        ),
        (
            "429 rate limited",
            ScriptedReply::error_json(
                429,
                json!({ "error": { "message": "Quota exceeded" } }).to_string(),
            ),
            ConnectionTestFailure::RateLimited,
            None,
        ),
        (
            "200 non-JSON web page",
            ScriptedReply::raw(200, "text/html", "<html><body>Welcome</body></html>"),
            ConnectionTestFailure::ServiceError,
            None,
        ),
        (
            "500 internal error",
            ScriptedReply::error_json(500, json!({ "error": { "message": "Boom" } }).to_string()),
            ConnectionTestFailure::ServiceError,
            Some("Boom"),
        ),
        (
            "hanging response timeout",
            ScriptedReply::HangHeaders(Duration::from_secs(2)),
            ConnectionTestFailure::Timeout,
            None,
        ),
    ];

    let total = cases.len();
    let (replies, expected_cases): (Vec<_>, Vec<_>) = cases
        .into_iter()
        .map(|(label, reply, kind, server_msg)| (reply, (label, kind, server_msg)))
        .unzip();
    let server = FakeHttpServer::start(replies);

    for (label, expected_kind, expected_server_message) in expected_cases {
        let outcome = test_connection(
            &ConnectionTestRequest {
                endpoint: server.base_url(),
                remote_model: "ghost".to_owned(),
                credential: Some(SecretString::new("sk-key")),
                reasoning_effort: None,
            },
            &config,
            &CancelToken::new(),
        );
        match outcome {
            ConnectionTestOutcome::Err {
                kind,
                detail,
                server_message,
            } => {
                assert_eq!(kind, expected_kind, "case '{label}' (detail: {detail})");
                if let Some(expected_msg) = expected_server_message {
                    assert_eq!(
                        server_message.as_deref(),
                        Some(expected_msg),
                        "case '{label}'"
                    );
                } else if label == "200 non-JSON web page" {
                    assert_eq!(server_message, None);
                }
            }
            other => panic!("case '{label}': expected Err({expected_kind:?}), got {other:?}"),
        }
    }

    assert_eq!(server.requests().len(), total);
}

#[test]
fn probe_honors_pre_cancelled_and_in_flight_cancellation_and_probe_timeout() {
    let cancel = CancelToken::new();
    cancel.cancel();
    let outcome = test_connection(
        &ConnectionTestRequest {
            endpoint: "http://127.0.0.1:1/v1".to_owned(),
            remote_model: "m".to_owned(),
            credential: None,
            reasoning_effort: None,
        },
        &probe_config(500),
        &cancel,
    );
    assert!(matches!(
        outcome,
        ConnectionTestOutcome::Err {
            kind: ConnectionTestFailure::Cancelled,
            ..
        }
    ));

    let server = FakeHttpServer::start(vec![
        ScriptedReply::HangHeaders(Duration::from_secs(5)),
        ScriptedReply::HangHeaders(Duration::from_secs(5)),
    ]);
    let in_flight = CancelToken::new();
    let stopper = in_flight.clone();
    let handle = thread::spawn(move || {
        thread::sleep(Duration::from_millis(60));
        stopper.cancel();
    });
    let started = Instant::now();
    let cancelled = test_connection(
        &ConnectionTestRequest {
            endpoint: server.base_url(),
            remote_model: "m".to_owned(),
            credential: None,
            reasoning_effort: None,
        },
        &probe_config(5_000),
        &in_flight,
    );
    handle.join().unwrap();
    assert!(matches!(
        cancelled,
        ConnectionTestOutcome::Err {
            kind: ConnectionTestFailure::Cancelled,
            ..
        }
    ));
    assert!(started.elapsed() < Duration::from_secs(2));

    let started = Instant::now();
    let timed_out = test_connection(
        &ConnectionTestRequest {
            endpoint: server.base_url(),
            remote_model: "m".to_owned(),
            credential: None,
            reasoning_effort: None,
        },
        &probe_config(120),
        &CancelToken::new(),
    );
    assert!(matches!(
        timed_out,
        ConnectionTestOutcome::Err {
            kind: ConnectionTestFailure::Timeout,
            ..
        }
    ));
    assert!(started.elapsed() < Duration::from_secs(2));
}
