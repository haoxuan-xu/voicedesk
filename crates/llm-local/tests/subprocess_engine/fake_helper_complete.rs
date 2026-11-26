use std::io::Write;
use std::thread;
use std::time::Duration;

use llm_local::wire::{
    AvailabilityReply, ChunkReply, CompleteRequest, DoneReply, REPLY_PREFIX, Reply, WireError,
    WireRole, WireTokenUsage, write_reply,
};

use super::fake_helper::{HelperArgs, write_marker, write_raw};

pub(super) fn handle_complete(
    args: &HelperArgs,
    launch: usize,
    req: &CompleteRequest,
    out: &mut impl Write,
) -> bool {
    let prompt = req
        .messages
        .last()
        .map(|m| m.content.as_str())
        .unwrap_or_default();

    if args.mode == "chatter" {
        write_raw(out, b"loading weights...\n");
        write_raw(out, b"bad bytes \x80\x81 before ");
        let _ = write_reply(
            out,
            &Reply::Chunk(ChunkReply {
                delta: "clean ".to_owned(),
            }),
        );
        write_raw(out, b"between chunks chatter\r\n");
        let _ = write_reply(
            out,
            &Reply::Chunk(ChunkReply {
                delta: "reply".to_owned(),
            }),
        );
        let _ = write_reply(out, &Reply::Done(DoneReply::default()));
        return true;
    }

    if args.mode == "crash-first-launch" && launch == 1 {
        let _ = write_reply(
            out,
            &Reply::Chunk(ChunkReply {
                delta: "partial-".to_owned(),
            }),
        );
        return false;
    }

    if args.mode == "malformed-first-launch" && launch == 1 {
        write_marker(args.marker.as_ref());
        write_raw(out, format!("{REPLY_PREFIX}{{not-valid-json\n").as_bytes());
        thread::sleep(Duration::from_secs(60));
        return true;
    }

    match prompt {
        "echo-fields" => {
            let roles: Vec<&str> = req
                .messages
                .iter()
                .map(|m| match m.role {
                    WireRole::System => "system",
                    WireRole::User => "user",
                    WireRole::Assistant => "assistant",
                })
                .collect();
            let contents: Vec<&str> = req.messages.iter().map(|m| m.content.as_str()).collect();
            let summary = format!(
                "pid={}|model={}|roles={}|contents={}|temp={}|max={}|stream={}",
                std::process::id(),
                req.model_id.as_deref().unwrap_or("none"),
                roles.join(","),
                contents.join("/"),
                req.temperature
                    .map_or_else(|| "none".to_owned(), |t| format!("{t:.2}")),
                req.max_tokens
                    .map_or_else(|| "none".to_owned(), |n| n.to_string()),
                req.stream
                    .map_or_else(|| "none".to_owned(), |b| b.to_string()),
            );
            let _ = write_reply(out, &Reply::Chunk(ChunkReply { delta: summary }));
            let _ = write_reply(out, &Reply::Done(DoneReply::default()));
        }
        "multi-script-stream" => {
            for part in ["こんにちは、", "مرحبا ", "Γειά ", "🚀"] {
                let _ = write_reply(
                    out,
                    &Reply::Chunk(ChunkReply {
                        delta: part.to_owned(),
                    }),
                );
            }
            let _ = write_reply(
                out,
                &Reply::Done(DoneReply {
                    usage: Some(WireTokenUsage {
                        prompt_tokens: 14,
                        completion_tokens: 9,
                        total_tokens: Some(23),
                    }),
                    truncated: None,
                }),
            );
        }
        "usage-computed-total" => {
            let _ = write_reply(
                out,
                &Reply::Chunk(ChunkReply {
                    delta: "ok".to_owned(),
                }),
            );
            let _ = write_reply(
                out,
                &Reply::Done(DoneReply {
                    usage: Some(WireTokenUsage {
                        prompt_tokens: 11,
                        completion_tokens: 7,
                        total_tokens: None,
                    }),
                    truncated: None,
                }),
            );
        }
        "empty-done-with-usage" => {
            let _ = write_reply(
                out,
                &Reply::Done(DoneReply {
                    usage: Some(WireTokenUsage {
                        prompt_tokens: 5,
                        completion_tokens: 0,
                        total_tokens: Some(5),
                    }),
                    truncated: None,
                }),
            );
        }
        "truncated" => {
            let _ = write_reply(
                out,
                &Reply::Chunk(ChunkReply {
                    delta: "cut-off".to_owned(),
                }),
            );
            let _ = write_reply(
                out,
                &Reply::Done(DoneReply {
                    usage: Some(WireTokenUsage {
                        prompt_tokens: 8,
                        completion_tokens: 4,
                        total_tokens: Some(12),
                    }),
                    truncated: Some(true),
                }),
            );
        }
        "usage-none" => {
            let _ = write_reply(
                out,
                &Reply::Chunk(ChunkReply {
                    delta: "no-usage".to_owned(),
                }),
            );
            let _ = write_reply(out, &Reply::Done(DoneReply::default()));
        }
        "pid" => {
            let _ = write_reply(
                out,
                &Reply::Chunk(ChunkReply {
                    delta: std::process::id().to_string(),
                }),
            );
            let _ = write_reply(out, &Reply::Done(DoneReply::default()));
        }
        "slow-pid" => {
            thread::sleep(Duration::from_millis(120));
            let _ = write_reply(
                out,
                &Reply::Chunk(ChunkReply {
                    delta: std::process::id().to_string(),
                }),
            );
            let _ = write_reply(out, &Reply::Done(DoneReply::default()));
        }
        "rate-limited-error" => {
            let _ = write_reply(
                out,
                &Reply::Error(WireError {
                    kind: "rateLimited".to_owned(),
                    message: "too many requests".to_owned(),
                    retryable: Some(true),
                }),
            );
        }
        "mid-stream-error" => {
            let _ = write_reply(
                out,
                &Reply::Chunk(ChunkReply {
                    delta: "before-error".to_owned(),
                }),
            );
            let _ = write_reply(
                out,
                &Reply::Error(WireError {
                    kind: "llmEngine".to_owned(),
                    message: "context limit reached".to_owned(),
                    retryable: Some(false),
                }),
            );
        }
        "malformed-json" => {
            write_raw(out, format!("{REPLY_PREFIX}{{broken\n").as_bytes());
        }
        "invalid-utf8" => {
            let mut raw = REPLY_PREFIX.as_bytes().to_vec();
            raw.extend_from_slice(b"{\"type\":\"chunk\",\"delta\":\"\xff\xfe\"}\n");
            write_raw(out, &raw);
        }
        "unexpected-reply" => {
            let _ = write_reply(out, &Reply::Availability(AvailabilityReply::available()));
        }
        "hang-before-first" => {
            write_marker(args.marker.as_ref());
            loop {
                thread::sleep(Duration::from_secs(60));
            }
        }
        "hang-mid-stream" => {
            write_marker(args.marker.as_ref());
            let _ = write_reply(
                out,
                &Reply::Chunk(ChunkReply {
                    delta: "chunk-1".to_owned(),
                }),
            );
            loop {
                thread::sleep(Duration::from_secs(60));
            }
        }
        "steady-stream" => {
            for part in ["a", "b", "c", "d"] {
                thread::sleep(Duration::from_millis(150));
                let _ = write_reply(
                    out,
                    &Reply::Chunk(ChunkReply {
                        delta: part.to_owned(),
                    }),
                );
            }
            let _ = write_reply(out, &Reply::Done(DoneReply::default()));
        }
        _ => {
            let _ = write_reply(
                out,
                &Reply::Chunk(ChunkReply {
                    delta: format!("pid={}", std::process::id()),
                }),
            );
            let _ = write_reply(out, &Reply::Done(DoneReply::default()));
        }
    }

    true
}
