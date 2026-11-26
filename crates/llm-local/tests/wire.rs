use std::io::Cursor;

use dictation_types::{
    AppError, ErrorKind, LlmMessage, LlmRequest, LlmRole, ModelId, PermissionKind, TokenUsage,
};
use llm_local::wire::{
    Availability, AvailabilityReply, CheckAvailabilityRequest, ChunkReply, CompleteRequest,
    DoneReply, HelloReply, HelloRequest, PROTOCOL_VERSION, REPLY_PREFIX, Reply, Request,
    UnavailableReason, WireError, WireMessage, WireRole, WireTokenUsage, decode_handshake_reply,
    decode_reply, encode_reply, encode_request, read_raw_line, split_reply_prefix, write_reply,
    write_request,
};
use serde_json::{Value, json};

#[test]
fn hello_and_check_availability_requests_match_documented_json() {
    let hello: Value = serde_json::from_str(&encode_request(&Request::hello()).unwrap()).unwrap();
    assert_eq!(
        hello,
        json!({ "type": "hello", "protocolVersion": PROTOCOL_VERSION })
    );

    let check: Value =
        serde_json::from_str(&encode_request(&Request::check_availability()).unwrap()).unwrap();
    assert_eq!(check, json!({ "type": "checkAvailability" }));

    assert_eq!(
        serde_json::from_value::<Request>(hello).unwrap(),
        Request::Hello(HelloRequest {
            protocol_version: PROTOCOL_VERSION,
        })
    );
    assert_eq!(
        serde_json::from_value::<Request>(check).unwrap(),
        Request::CheckAvailability(CheckAvailabilityRequest {})
    );
}

#[test]
fn complete_request_preserves_every_llm_request_field_and_omits_unset_options() {
    let minimal = LlmRequest::new(vec![
        LlmMessage::system("Fix typos."),
        LlmMessage::user("bonjour"),
    ]);
    let wire_minimal = CompleteRequest::try_from_llm_request(&minimal).unwrap();
    let json_minimal: Value =
        serde_json::from_str(&encode_request(&Request::Complete(wire_minimal)).unwrap()).unwrap();
    assert_eq!(
        json_minimal,
        json!({
            "type": "complete",
            "messages": [
                { "role": "system", "content": "Fix typos." },
                { "role": "user", "content": "bonjour" }
            ]
        })
    );

    let mut full = LlmRequest::new(vec![
        LlmMessage::system("System prompt"),
        LlmMessage::user("Question"),
        LlmMessage::assistant("Draft answer"),
    ])
    .with_model(ModelId::new("local-model-a"));
    full.temperature = Some(0.25);
    full.max_tokens = Some(128);
    full.stream = Some(true);

    let wire_full = CompleteRequest::try_from_llm_request(&full).unwrap();
    let encoded = encode_request(&Request::Complete(wire_full.clone())).unwrap();
    let json_full: Value = serde_json::from_str(&encoded).unwrap();
    assert_eq!(
        json_full,
        json!({
            "type": "complete",
            "modelId": "local-model-a",
            "messages": [
                { "role": "system", "content": "System prompt" },
                { "role": "user", "content": "Question" },
                { "role": "assistant", "content": "Draft answer" }
            ],
            "temperature": 0.25,
            "maxTokens": 128,
            "stream": true
        })
    );
    assert_eq!(
        serde_json::from_str::<Request>(&encoded).unwrap(),
        Request::Complete(wire_full)
    );
}

#[test]
fn non_finite_temperature_is_rejected_before_encoding() {
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let mut request = LlmRequest::new(vec![LlmMessage::user("hello")]);
        request.temperature = Some(bad);
        let err = CompleteRequest::try_from_llm_request(&request).unwrap_err();
        assert_eq!(err.kind, ErrorKind::Validation, "{bad:?}: {err}");
    }
}

#[test]
fn role_round_trips_between_domain_and_wire() {
    for (domain, wire) in [
        (LlmRole::System, WireRole::System),
        (LlmRole::User, WireRole::User),
        (LlmRole::Assistant, WireRole::Assistant),
    ] {
        assert_eq!(WireRole::from(domain), wire);
        assert_eq!(LlmRole::from(wire), domain);
    }
    let msg = WireMessage::from(&LlmMessage::user("こんにちは"));
    assert_eq!(msg.role, WireRole::User);
    assert_eq!(msg.content, "こんにちは");
}

#[test]
fn replies_decode_from_documented_json_and_round_trip() {
    let cases = [
        (
            r#"{"type":"hello","protocolVersion":1}"#,
            Reply::Hello(HelloReply {
                protocol_version: 1,
            }),
        ),
        (
            r#"{"type":"availability","available":true}"#,
            Reply::Availability(AvailabilityReply::available()),
        ),
        (
            r#"{"type":"availability","available":false,"reason":"unsupportedOsVersion","detail":"requires newer OS"}"#,
            Reply::Availability(AvailabilityReply::unavailable(
                UnavailableReason::UnsupportedOsVersion,
                Some("requires newer OS".to_owned()),
            )),
        ),
        (
            r#"{"type":"chunk","delta":"Olá "}"#,
            Reply::Chunk(ChunkReply {
                delta: "Olá ".to_owned(),
            }),
        ),
        (
            r#"{"type":"done"}"#,
            Reply::Done(DoneReply {
                usage: None,
                truncated: None,
            }),
        ),
        (
            r#"{"type":"done","usage":{"promptTokens":12,"completionTokens":8,"totalTokens":20}}"#,
            Reply::Done(DoneReply {
                usage: Some(WireTokenUsage {
                    prompt_tokens: 12,
                    completion_tokens: 8,
                    total_tokens: Some(20),
                }),
                truncated: None,
            }),
        ),
        (
            r#"{"type":"done","usage":{"promptTokens":12,"completionTokens":512,"totalTokens":524},"truncated":true}"#,
            Reply::Done(DoneReply {
                usage: Some(WireTokenUsage {
                    prompt_tokens: 12,
                    completion_tokens: 512,
                    total_tokens: Some(524),
                }),
                truncated: Some(true),
            }),
        ),
        (
            r#"{"type":"error","kind":"llmEngine","message":"out of memory","retryable":false}"#,
            Reply::Error(WireError {
                kind: "llmEngine".to_owned(),
                message: "out of memory".to_owned(),
                retryable: Some(false),
            }),
        ),
    ];

    for (raw, expected) in cases {
        let decoded = decode_reply(raw.as_bytes()).unwrap_or_else(|e| panic!("{raw}: {e}"));
        assert_eq!(decoded, expected, "{raw}");
        let re_encoded = encode_reply(&decoded).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&re_encoded).unwrap(),
            serde_json::from_str::<Value>(raw).unwrap(),
            "{raw}"
        );
    }
}

#[test]
fn optional_fields_accept_null_or_omission() {
    let done_null = decode_reply(br#"{"type":"done","usage":null,"truncated":null}"#).unwrap();
    assert_eq!(done_null, Reply::Done(DoneReply::default()));

    let usage_without_total =
        decode_reply(br#"{"type":"done","usage":{"promptTokens":15,"completionTokens":9}}"#)
            .unwrap();
    let Reply::Done(DoneReply {
        usage: Some(wire_usage),
        truncated: None,
    }) = usage_without_total
    else {
        panic!("expected done with usage");
    };
    assert_eq!(TokenUsage::from(wire_usage), TokenUsage::new(15, 9));

    let error_without_retryable =
        decode_reply(br#"{"type":"error","kind":"timeout","message":"slow"}"#).unwrap();
    let Reply::Error(wire_error) = error_without_retryable else {
        panic!("expected error");
    };
    let app_error = wire_error.into_app_error().unwrap();
    assert_eq!(app_error.kind, ErrorKind::Timeout);
    assert!(app_error.retryable);
}

#[test]
fn availability_validation_enforces_reason_invariants_and_covers_all_reasons() {
    let available = AvailabilityReply::available().into_availability().unwrap();
    assert_eq!(available, Availability::Available);
    assert!(available.is_available());

    let reasons = [
        (
            "unsupportedOsVersion",
            UnavailableReason::UnsupportedOsVersion,
        ),
        ("featureDisabled", UnavailableReason::FeatureDisabled),
        (
            "unsupportedHardware",
            UnavailableReason::UnsupportedHardware,
        ),
        ("modelNotReady", UnavailableReason::ModelNotReady),
        ("other", UnavailableReason::Other),
    ];
    for (wire_name, expected_reason) in reasons {
        let raw = format!(
            r#"{{"type":"availability","available":false,"reason":"{wire_name}","detail":"why"}}"#
        );
        let Reply::Availability(reply) = decode_reply(raw.as_bytes()).unwrap() else {
            panic!("expected availability reply");
        };
        let availability = reply.into_availability().unwrap();
        assert!(!availability.is_available());
        assert_eq!(
            availability,
            Availability::Unavailable {
                reason: expected_reason,
                detail: Some("why".to_owned()),
            }
        );
    }

    let missing_reason = AvailabilityReply {
        available: false,
        reason: None,
        detail: Some("no reason".to_owned()),
    }
    .into_availability()
    .unwrap_err();
    assert_eq!(missing_reason.kind, ErrorKind::LlmEngine);

    let contradictory_reason = AvailabilityReply {
        available: true,
        reason: Some(UnavailableReason::FeatureDisabled),
        detail: None,
    }
    .into_availability()
    .unwrap_err();
    assert_eq!(contradictory_reason.kind, ErrorKind::LlmEngine);

    let unknown_reason =
        decode_reply(br#"{"type":"availability","available":false,"reason":"bogusReason"}"#)
            .unwrap_err();
    assert_eq!(unknown_reason.kind, ErrorKind::LlmEngine);
}

#[test]
fn unknown_fields_are_rejected_on_requests_and_current_version_replies() {
    let bad_requests = [
        r#"{"type":"hello","protocolVersion":1,"extra":true}"#,
        r#"{"type":"checkAvailability","extra":true}"#,
        r#"{"type":"complete","messages":[],"extra":true}"#,
        r#"{"type":"complete","messages":[{"role":"user","content":"hi","extra":1}]}"#,
    ];
    for raw in bad_requests {
        assert!(
            serde_json::from_str::<Request>(raw).is_err(),
            "request with unknown field was accepted: {raw}"
        );
    }

    let bad_replies = [
        r#"{"type":"hello","protocolVersion":1,"extra":true}"#,
        r#"{"type":"availability","available":true,"extra":true}"#,
        r#"{"type":"chunk","delta":"a","extra":true}"#,
        r#"{"type":"done","extra":true}"#,
        r#"{"type":"done","usage":{"promptTokens":1,"completionTokens":1,"extra":true}}"#,
        r#"{"type":"error","kind":"llmEngine","message":"x","extra":true}"#,
    ];
    for raw in bad_replies {
        let err = decode_reply(raw.as_bytes()).expect_err(raw);
        assert_eq!(err.kind, ErrorKind::LlmEngine, "{raw}: {err}");
    }
}

#[test]
fn handshake_decoder_reports_version_mismatch_even_with_future_fields() {
    let future = br#"{"type":"hello","protocolVersion":2,"newCapability":"tools"}"#;
    let reply = decode_handshake_reply(future).unwrap();
    assert_eq!(
        reply,
        Reply::Hello(HelloReply {
            protocol_version: 2,
        })
    );

    let bad_same_version = br#"{"type":"hello","protocolVersion":1,"unexpectedField":true}"#;
    let err = decode_handshake_reply(bad_same_version).unwrap_err();
    assert_eq!(err.kind, ErrorKind::LlmEngine);

    let wrong_version_type = br#"{"type":"hello","protocolVersion":"2"}"#;
    let err = decode_handshake_reply(wrong_version_type).unwrap_err();
    assert_eq!(err.kind, ErrorKind::LlmEngine);
}

#[test]
fn wire_error_round_trips_known_and_custom_error_kinds_and_rejects_empty_kind() {
    let known = [
        AppError::validation("bad input"),
        AppError::not_found("missing"),
        AppError::already_exists("duplicate"),
        AppError::permission_denied(Some(PermissionKind::Microphone), "denied"),
        AppError::audio("audio"),
        AppError::asr("asr"),
        AppError::llm("llm"),
        AppError::injection("inject"),
        AppError::hotkey("hotkey"),
        AppError::storage("storage"),
        AppError::secret("secret"),
        AppError::model("model"),
        AppError::checksum_mismatch("checksum"),
        AppError::network("network"),
        AppError::rate_limited("rate"),
        AppError::timeout("timeout"),
        AppError::cancelled("cancelled"),
        AppError::unsupported("unsupported"),
        AppError::internal("internal"),
        AppError::new(ErrorKind::Custom("guardrailBlocked".to_owned()), "blocked")
            .with_retryable(false),
    ];

    for original in known {
        let wire = WireError::from(&original);
        let decoded = wire.into_app_error().unwrap();
        let expected_kind = match original.kind {
            ErrorKind::PermissionDenied(_) => ErrorKind::PermissionDenied(None),
            other => other,
        };
        assert_eq!(decoded.kind, expected_kind);
        assert_eq!(decoded.message, original.message);
        assert_eq!(decoded.retryable, original.retryable);
    }

    let empty_kind = WireError {
        kind: "   ".to_owned(),
        message: "bad".to_owned(),
        retryable: None,
    }
    .into_app_error()
    .unwrap_err();
    assert_eq!(empty_kind.kind, ErrorKind::LlmEngine);
}

#[test]
fn framing_helpers_separate_chatter_strip_crlf_and_preserve_prefix_inside_delta() {
    let mut request_buf = Vec::new();
    write_request(&mut request_buf, &Request::hello()).unwrap();
    assert!(request_buf.ends_with(b"\n"));
    let mut cursor = Cursor::new(request_buf);
    let line = read_raw_line(&mut cursor).unwrap().unwrap();
    assert_eq!(
        serde_json::from_slice::<Request>(&line).unwrap(),
        Request::hello()
    );
    assert_eq!(read_raw_line(&mut cursor).unwrap(), None);

    let mut reply_buf = Vec::new();
    let reply = Reply::Chunk(ChunkReply {
        delta: format!("text mentioning {REPLY_PREFIX}inside"),
    });
    write_reply(&mut reply_buf, &reply).unwrap();
    assert!(reply_buf.starts_with(REPLY_PREFIX.as_bytes()));

    let mut stream = Vec::new();
    stream.extend_from_slice(b"non-utf8 log: \xff\xfe\r\n");
    stream.extend_from_slice(b"partial chatter ");
    stream.extend_from_slice(&reply_buf);
    let mut reader = Cursor::new(stream);

    let first = read_raw_line(&mut reader).unwrap().unwrap();
    assert_eq!(
        split_reply_prefix(&first),
        (&b"non-utf8 log: \xff\xfe"[..], None)
    );

    let second = read_raw_line(&mut reader).unwrap().unwrap();
    let (chatter, payload) = split_reply_prefix(&second);
    assert_eq!(chatter, b"partial chatter ");
    let parsed = decode_reply(payload.unwrap()).unwrap();
    assert_eq!(parsed, reply);
}
