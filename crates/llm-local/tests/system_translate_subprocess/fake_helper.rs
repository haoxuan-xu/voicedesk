use std::fs;
use std::io::{self, BufReader, Write};
use std::path::PathBuf;
use std::process::exit;
use std::thread;
use std::time::Duration;

use dictation_types::AppError;
use llm_local::translate_wire::{
    AvailabilityReply, HelloReply, LanguagePairStatus, LanguagePairStatusItem, LanguagePairsReply,
    PROTOCOL_VERSION, Reply, Request, TranslatedReply, TranslationUnavailableReason, WireError,
    read_raw_line, write_reply,
};

pub fn run(args: &[String]) -> ! {
    let mut mode = "normal".to_owned();
    let mut marker: Option<PathBuf> = None;
    for arg in args {
        if let Some(value) = arg.strip_prefix("--mode=") {
            mode = value.to_owned();
        } else if let Some(value) = arg.strip_prefix("--marker=") {
            marker = Some(PathBuf::from(value));
        }
    }

    let stdin = io::stdin();
    let mut reader = BufReader::new(stdin.lock());
    let stdout = io::stdout();
    let mut out = stdout.lock();

    if mode == "chatter" {
        out.write_all(b"noisy native framework banner\n").unwrap();
        out.flush().unwrap();
    }

    let mut handshaked = false;
    while let Some(raw_line) = read_raw_line(&mut reader).unwrap() {
        let req: Request = match serde_json::from_slice(&raw_line) {
            Ok(req) => req,
            Err(err) => {
                write_reply(
                    &mut out,
                    &Reply::Error(WireError::from(&AppError::validation(err.to_string()))),
                )
                .unwrap();
                continue;
            }
        };

        match req {
            Request::Hello(hello) => {
                if mode == "wrong-version" {
                    write_reply(
                        &mut out,
                        &Reply::Hello(HelloReply {
                            protocol_version: PROTOCOL_VERSION + 1,
                        }),
                    )
                    .unwrap();
                    continue;
                }
                if mode == "hang-handshake" {
                    thread::sleep(Duration::from_secs(30));
                    exit(0);
                }
                if hello.protocol_version != PROTOCOL_VERSION {
                    write_reply(
                        &mut out,
                        &Reply::Error(WireError::from(&AppError::unsupported("bad version"))),
                    )
                    .unwrap();
                    continue;
                }
                handshaked = true;
                write_reply(
                    &mut out,
                    &Reply::Hello(HelloReply {
                        protocol_version: PROTOCOL_VERSION,
                    }),
                )
                .unwrap();
            }
            Request::CheckAvailability(_) => {
                assert!(handshaked);
                match mode.as_str() {
                    "unavailable-os" => write_reply(
                        &mut out,
                        &Reply::Availability(AvailabilityReply::unavailable(
                            TranslationUnavailableReason::UnsupportedOsVersion,
                            Some("requires macOS 26".to_owned()),
                        )),
                    )
                    .unwrap(),
                    "unavailable-other" => write_reply(
                        &mut out,
                        &Reply::Availability(AvailabilityReply::unavailable(
                            TranslationUnavailableReason::Other,
                            Some("no languages".to_owned()),
                        )),
                    )
                    .unwrap(),
                    _ => write_reply(
                        &mut out,
                        &Reply::Availability(AvailabilityReply::available(vec![
                            "de".to_owned(),
                            "en".to_owned(),
                            "ja".to_owned(),
                            "zh".to_owned(),
                        ])),
                    )
                    .unwrap(),
                }
            }
            Request::CheckLanguagePairs(req) => {
                assert!(handshaked);
                if mode == "unavailable-os" {
                    write_reply(
                        &mut out,
                        &Reply::Error(WireError::from(
                            &AppError::system_translation_unsupported_os_version(
                                "requires macOS 26",
                            ),
                        )),
                    )
                    .unwrap();
                    continue;
                }
                let items = req
                    .source_languages
                    .iter()
                    .map(|src| {
                        let status = if req.target_language == "fi" || src == "fi" {
                            LanguagePairStatus::Unsupported
                        } else if src == &req.target_language {
                            LanguagePairStatus::SameLanguage
                        } else if src == "ja" {
                            LanguagePairStatus::Installed
                        } else {
                            LanguagePairStatus::NotInstalled
                        };
                        LanguagePairStatusItem {
                            source_language: src.clone(),
                            target_language: req.target_language.clone(),
                            status,
                        }
                    })
                    .collect();
                write_reply(
                    &mut out,
                    &Reply::LanguagePairs(LanguagePairsReply { items }),
                )
                .unwrap();
            }
            Request::Translate(req) => {
                assert!(handshaked);
                if mode == "hang-translate" {
                    if let Some(path) = &marker {
                        fs::write(path, std::process::id().to_string()).unwrap();
                    }
                    thread::sleep(Duration::from_secs(30));
                    exit(0);
                }
                if mode == "crash-once"
                    && let Some(path) = &marker
                    && !path.exists()
                {
                    fs::write(path, "crashed").unwrap();
                    exit(42);
                }
                if mode == "unavailable-os" {
                    write_reply(
                        &mut out,
                        &Reply::Error(WireError::from(
                            &AppError::system_translation_unsupported_os_version(
                                "requires macOS 26",
                            ),
                        )),
                    )
                    .unwrap();
                    continue;
                }
                if req.text == "pack-missing" {
                    write_reply(
                        &mut out,
                        &Reply::Error(WireError::from(
                            &AppError::system_translation_language_pack_missing(
                                "language pack not installed",
                            ),
                        )),
                    )
                    .unwrap();
                    continue;
                }
                if req.text == "unsupported-lang" {
                    write_reply(
                        &mut out,
                        &Reply::Error(WireError::from(
                            &AppError::system_translation_unsupported_language(
                                "language not supported",
                            ),
                        )),
                    )
                    .unwrap();
                    continue;
                }
                let source = req
                    .source_language
                    .or_else(|| {
                        req.source_language_candidates
                            .as_ref()
                            .and_then(|list| list.first().cloned())
                    })
                    .unwrap_or_else(|| "und".to_owned());
                let pid = std::process::id();
                write_reply(
                    &mut out,
                    &Reply::Translated(TranslatedReply {
                        text: format!("[{pid}:{source}->{}] {}", req.target_language, req.text),
                        source_language: source,
                        target_language: req.target_language,
                    }),
                )
                .unwrap();
            }
        }
    }
    exit(0);
}
