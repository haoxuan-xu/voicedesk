//! Wire protocol validation tests for [`llm_local::translate_wire`].
//!
//! Runs on every platform without requiring a compiled macOS Swift binary.

use std::io::Cursor;

use dictation_types::{AppError, ErrorKind, Language, TranslationRequest};
use llm_local::translate_wire::{
    AvailabilityReply, CheckLanguagePairsRequest, HelloReply, LanguagePairStatus,
    LanguagePairStatusItem, LanguagePairsReply, PROTOCOL_VERSION, REPLY_PREFIX, Reply, Request,
    TranslateRequest, TranslatedReply, TranslationAvailability, TranslationUnavailableReason,
    WireError, decode_handshake_reply, decode_reply, encode_reply, encode_request, read_raw_line,
    split_reply_prefix, write_reply, write_request,
};

#[test]
fn requests_round_trip_with_camel_case_and_reject_unknown_fields() {
    let hello = Request::hello();
    let encoded = encode_request(&hello).unwrap();
    assert_eq!(encoded, r#"{"type":"hello","protocolVersion":1}"#);
    assert_eq!(serde_json::from_str::<Request>(&encoded).unwrap(), hello);

    let check = Request::check_availability();
    assert_eq!(
        encode_request(&check).unwrap(),
        r#"{"type":"checkAvailability"}"#
    );

    let pairs = Request::CheckLanguagePairs(
        CheckLanguagePairsRequest::try_from_languages(
            &[
                Language::parse("zh").unwrap(),
                Language::parse("en").unwrap(),
            ],
            &Language::parse("ja").unwrap(),
        )
        .unwrap(),
    );
    let pairs_json = encode_request(&pairs).unwrap();
    assert_eq!(
        pairs_json,
        r#"{"type":"checkLanguagePairs","sourceLanguages":["zh","en"],"targetLanguage":"ja"}"#
    );
    assert_eq!(serde_json::from_str::<Request>(&pairs_json).unwrap(), pairs);

    let translate = Request::Translate(
        TranslateRequest::try_from_translation_request(&TranslationRequest {
            text: "Hola mundo".to_owned(),
            source_language: Some(Language::parse("es").unwrap()),
            source_language_candidates: vec![
                Language::parse("es").unwrap(),
                Language::parse("fr").unwrap(),
            ],
            target_language: Language::parse("de").unwrap(),
        })
        .unwrap(),
    );
    let translate_json = encode_request(&translate).unwrap();
    assert_eq!(
        translate_json,
        r#"{"type":"translate","text":"Hola mundo","sourceLanguage":"es","sourceLanguageCandidates":["es","fr"],"targetLanguage":"de"}"#
    );
    assert_eq!(
        serde_json::from_str::<Request>(&translate_json).unwrap(),
        translate
    );

    for bad in [
        r#"{"type":"hello","protocolVersion":1,"extra":true}"#,
        r#"{"type":"checkAvailability","extra":1}"#,
        r#"{"type":"checkLanguagePairs","sourceLanguages":["en"],"targetLanguage":"de","extra":1}"#,
        r#"{"type":"translate","text":"hi","targetLanguage":"de","extra":1}"#,
        r#"{"type":"unknownOp"}"#,
    ] {
        assert!(
            serde_json::from_str::<Request>(bad).is_err(),
            "expected request rejection for {bad}"
        );
    }
}

#[test]
fn request_builders_reject_empty_inputs() {
    let blank = TranslationRequest {
        text: "   \n\t  ".to_owned(),
        source_language: None,
        source_language_candidates: Vec::new(),
        target_language: Language::parse("en").unwrap(),
    };
    assert_eq!(
        TranslateRequest::try_from_translation_request(&blank)
            .unwrap_err()
            .kind,
        ErrorKind::Validation
    );

    assert_eq!(
        CheckLanguagePairsRequest::try_from_languages(&[], &Language::parse("en").unwrap())
            .unwrap_err()
            .kind,
        ErrorKind::Validation
    );
}

#[test]
fn replies_round_trip_and_enforce_availability_invariants() {
    let available = Reply::Availability(AvailabilityReply::available(vec![
        "en".to_owned(),
        "ja".to_owned(),
    ]));
    let available_json = encode_reply(&available).unwrap();
    assert_eq!(
        available_json,
        r#"{"type":"availability","available":true,"supportedLanguages":["en","ja"]}"#
    );
    let Reply::Availability(parsed) = decode_reply(available_json.as_bytes()).unwrap() else {
        panic!("expected availability reply");
    };
    assert_eq!(
        parsed.into_availability().unwrap(),
        TranslationAvailability::Available {
            supported_languages: vec!["en".to_owned(), "ja".to_owned()],
        }
    );

    let unavailable = Reply::Availability(AvailabilityReply::unavailable(
        TranslationUnavailableReason::UnsupportedOsVersion,
        Some("requires macOS 26".to_owned()),
    ));
    let unavailable_json = encode_reply(&unavailable).unwrap();
    let Reply::Availability(parsed_unavail) = decode_reply(unavailable_json.as_bytes()).unwrap()
    else {
        panic!("expected unavailable reply");
    };
    assert_eq!(
        parsed_unavail.into_availability().unwrap(),
        TranslationAvailability::Unavailable {
            reason: TranslationUnavailableReason::UnsupportedOsVersion,
            detail: Some("requires macOS 26".to_owned()),
        }
    );

    let bad_available = AvailabilityReply {
        available: true,
        supported_languages: None,
        reason: Some(TranslationUnavailableReason::Other),
        detail: None,
    };
    assert_eq!(
        bad_available.into_availability().unwrap_err().kind,
        ErrorKind::LlmEngine
    );

    let bad_unavailable = AvailabilityReply {
        available: false,
        supported_languages: None,
        reason: None,
        detail: Some("missing reason".to_owned()),
    };
    assert_eq!(
        bad_unavailable.into_availability().unwrap_err().kind,
        ErrorKind::LlmEngine
    );

    let pairs = Reply::LanguagePairs(LanguagePairsReply {
        items: vec![
            LanguagePairStatusItem {
                source_language: "zh".to_owned(),
                target_language: "en".to_owned(),
                status: LanguagePairStatus::NotInstalled,
            },
            LanguagePairStatusItem {
                source_language: "en".to_owned(),
                target_language: "en".to_owned(),
                status: LanguagePairStatus::SameLanguage,
            },
            LanguagePairStatusItem {
                source_language: "fi".to_owned(),
                target_language: "en".to_owned(),
                status: LanguagePairStatus::Unsupported,
            },
            LanguagePairStatusItem {
                source_language: "ja".to_owned(),
                target_language: "en".to_owned(),
                status: LanguagePairStatus::Installed,
            },
        ],
    });
    let pairs_json = encode_reply(&pairs).unwrap();
    assert_eq!(decode_reply(pairs_json.as_bytes()).unwrap(), pairs);

    let translated = Reply::Translated(TranslatedReply {
        text: "Good morning".to_owned(),
        source_language: "ja".to_owned(),
        target_language: "en".to_owned(),
    });
    let translated_json = encode_reply(&translated).unwrap();
    assert_eq!(
        decode_reply(translated_json.as_bytes()).unwrap(),
        translated
    );
}

#[test]
fn wire_error_round_trips_all_system_translation_error_kinds() {
    let cases = [
        (
            "systemTranslationUnsupportedOsVersion",
            ErrorKind::SystemTranslationUnsupportedOsVersion,
        ),
        (
            "systemTranslationLanguagePackMissing",
            ErrorKind::SystemTranslationLanguagePackMissing,
        ),
        (
            "systemTranslationUnsupportedLanguage",
            ErrorKind::SystemTranslationUnsupportedLanguage,
        ),
        ("validation", ErrorKind::Validation),
        ("cancelled", ErrorKind::Cancelled),
        ("unsupported", ErrorKind::Unsupported),
        ("llmEngine", ErrorKind::LlmEngine),
    ];

    for (wire_kind, expected_kind) in cases {
        let app_error = AppError::new(expected_kind.clone(), "diagnostic detail");
        let wire = WireError::from(&app_error);
        assert_eq!(wire.kind, wire_kind);
        let decoded = wire.into_app_error().unwrap();
        assert_eq!(decoded.kind, expected_kind);
        assert_eq!(decoded.message, "diagnostic detail");
    }

    let empty_kind = WireError {
        kind: "   ".to_owned(),
        message: "bad".to_owned(),
        retryable: None,
    };
    assert_eq!(
        empty_kind.into_app_error().unwrap_err().kind,
        ErrorKind::LlmEngine
    );
}

#[test]
fn handshake_decoder_handles_future_protocol_version_with_extra_fields() {
    let future = br#"{"type":"hello","protocolVersion":99,"futureCapability":true}"#;
    assert_eq!(
        decode_handshake_reply(future).unwrap(),
        Reply::Hello(HelloReply {
            protocol_version: 99,
        })
    );

    let current_extra =
        format!(r#"{{"type":"hello","protocolVersion":{PROTOCOL_VERSION},"extra":true}}"#);
    assert!(decode_handshake_reply(current_extra.as_bytes()).is_err());
}

#[test]
fn framing_splits_chatter_and_non_utf8_prefix_before_reply_marker() {
    let mut raw = Vec::new();
    raw.extend_from_slice(&[0xFF, 0xFE, b' ']);
    raw.extend_from_slice(b"framework log ");
    write_reply(
        &mut raw,
        &Reply::Hello(HelloReply {
            protocol_version: PROTOCOL_VERSION,
        }),
    )
    .unwrap();

    let mut cursor = Cursor::new(raw);
    let line = read_raw_line(&mut cursor).unwrap().unwrap();
    let (chatter, payload) = split_reply_prefix(&line);
    assert_eq!(
        chatter,
        &[
            0xFF, 0xFE, b' ', b'f', b'r', b'a', b'm', b'e', b'w', b'o', b'r', b'k', b' ', b'l',
            b'o', b'g', b' '
        ]
    );
    let reply = decode_reply(payload.unwrap()).unwrap();
    assert_eq!(
        reply,
        Reply::Hello(HelloReply {
            protocol_version: PROTOCOL_VERSION,
        })
    );

    let mut req_buf = Vec::new();
    write_request(&mut req_buf, &Request::check_availability()).unwrap();
    assert!(!req_buf.starts_with(REPLY_PREFIX.as_bytes()));
    assert!(req_buf.ends_with(b"\n"));
}
