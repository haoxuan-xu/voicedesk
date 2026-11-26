use std::fs;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::thread;
use std::time::Duration;

use llm_local::wire::{
    AvailabilityReply, ChunkReply, HelloReply, PROTOCOL_VERSION, REPLY_PREFIX, Reply, Request,
    UnavailableReason, WireError, read_raw_line, write_reply,
};

use super::fake_helper_complete::handle_complete;

pub(super) struct HelperArgs {
    pub(super) mode: String,
    pub(super) marker: Option<PathBuf>,
    state_file: Option<PathBuf>,
}

fn parse_args(args: &[String]) -> HelperArgs {
    let mut mode = "normal".to_owned();
    let mut marker = None;
    let mut state_file = None;
    for arg in args {
        if let Some(value) = arg.strip_prefix("--mode=") {
            mode = value.to_owned();
        } else if let Some(value) = arg.strip_prefix("--marker=") {
            marker = Some(PathBuf::from(value));
        } else if let Some(value) = arg.strip_prefix("--state=") {
            state_file = Some(PathBuf::from(value));
        }
    }
    HelperArgs {
        mode,
        marker,
        state_file,
    }
}

pub(super) fn write_marker(marker: Option<&PathBuf>) {
    if let Some(path) = marker {
        let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
        if fs::write(&tmp, std::process::id().to_string()).is_ok() {
            let _ = fs::rename(&tmp, path);
        }
    }
}

fn next_launch_number(state_file: Option<&PathBuf>) -> usize {
    let Some(path) = state_file else {
        return 1;
    };
    let previous = fs::read_to_string(path)
        .ok()
        .and_then(|s| s.trim().parse::<usize>().ok())
        .unwrap_or(0);
    let current = previous + 1;
    let _ = fs::write(path, current.to_string());
    current
}

pub(super) fn write_raw(out: &mut impl Write, bytes: &[u8]) {
    let _ = out.write_all(bytes);
    let _ = out.flush();
}

pub fn run(args: &[String]) -> ExitCode {
    let args = parse_args(args);
    let launch = next_launch_number(args.state_file.as_ref());
    let stdin = io::stdin();
    let mut input = stdin.lock();
    let stdout = io::stdout();
    let mut out = stdout.lock();

    while let Ok(Some(line)) = read_raw_line(&mut input) {
        let Ok(request) = serde_json::from_slice::<Request>(&line) else {
            return ExitCode::from(2);
        };
        match request {
            Request::Hello(_) => {
                if !handle_hello(&args, &mut out) {
                    return ExitCode::from(42);
                }
            }
            Request::CheckAvailability(_) => {
                if !handle_availability(&args, &mut out) {
                    return ExitCode::from(42);
                }
            }
            Request::Complete(req) => {
                if !handle_complete(&args, launch, &req, &mut out) {
                    return ExitCode::from(42);
                }
            }
        }
    }
    ExitCode::SUCCESS
}

fn handle_hello(args: &HelperArgs, out: &mut impl Write) -> bool {
    match args.mode.as_str() {
        "exit-on-hello" => return false,
        "hang-on-hello" => {
            write_marker(args.marker.as_ref());
            loop {
                thread::sleep(Duration::from_secs(60));
            }
        }
        "version-mismatch" => {
            write_marker(args.marker.as_ref());
            write_raw(
                out,
                format!(
                    "{REPLY_PREFIX}{{\"type\":\"hello\",\"protocolVersion\":99,\"futureFlag\":true}}\n"
                )
                .as_bytes(),
            );
            thread::sleep(Duration::from_secs(60));
            return true;
        }
        "hello-error-unsupported" => {
            write_marker(args.marker.as_ref());
            let _ = write_reply(
                out,
                &Reply::Error(WireError {
                    kind: "unsupported".to_owned(),
                    message: "host protocol version is too old".to_owned(),
                    retryable: Some(false),
                }),
            );
            thread::sleep(Duration::from_secs(60));
            return true;
        }
        "unexpected-on-hello" => {
            write_marker(args.marker.as_ref());
            let _ = write_reply(
                out,
                &Reply::Chunk(ChunkReply {
                    delta: "wrong".to_owned(),
                }),
            );
            thread::sleep(Duration::from_secs(60));
            return true;
        }
        "chatter" => {
            write_raw(out, b"startup chatter line\n");
            write_raw(out, b"non-utf8 chatter: \xff\xfe\r\n");
            write_raw(out, b"glued chatter ");
            let _ = write_reply(
                out,
                &Reply::Hello(HelloReply {
                    protocol_version: PROTOCOL_VERSION,
                }),
            );
        }
        _ => {
            let _ = write_reply(
                out,
                &Reply::Hello(HelloReply {
                    protocol_version: PROTOCOL_VERSION,
                }),
            );
        }
    }
    true
}

fn handle_availability(args: &HelperArgs, out: &mut impl Write) -> bool {
    match args.mode.as_str() {
        "hang-on-availability" => {
            write_marker(args.marker.as_ref());
            loop {
                thread::sleep(Duration::from_secs(60));
            }
        }
        "unexpected-on-availability" => {
            write_marker(args.marker.as_ref());
            let _ = write_reply(
                out,
                &Reply::Chunk(ChunkReply {
                    delta: "not availability".to_owned(),
                }),
            );
            thread::sleep(Duration::from_secs(60));
        }
        "invalid-availability-missing-reason" => {
            write_raw(
                out,
                format!("{REPLY_PREFIX}{{\"type\":\"availability\",\"available\":false}}\n")
                    .as_bytes(),
            );
        }
        "unavailable-os" => {
            let _ = write_reply(
                out,
                &Reply::Availability(AvailabilityReply::unavailable(
                    UnavailableReason::UnsupportedOsVersion,
                    Some("requires a newer operating system".to_owned()),
                )),
            );
        }
        "unavailable-disabled" => {
            let _ = write_reply(
                out,
                &Reply::Availability(AvailabilityReply::unavailable(
                    UnavailableReason::FeatureDisabled,
                    Some("feature is turned off in settings".to_owned()),
                )),
            );
        }
        "unavailable-hardware" => {
            let _ = write_reply(
                out,
                &Reply::Availability(AvailabilityReply::unavailable(
                    UnavailableReason::UnsupportedHardware,
                    None,
                )),
            );
        }
        "unavailable-model-not-ready" => {
            let _ = write_reply(
                out,
                &Reply::Availability(AvailabilityReply::unavailable(
                    UnavailableReason::ModelNotReady,
                    Some("assets downloading".to_owned()),
                )),
            );
        }
        "unavailable-other" => {
            let _ = write_reply(
                out,
                &Reply::Availability(AvailabilityReply::unavailable(
                    UnavailableReason::Other,
                    Some("temporarily unavailable".to_owned()),
                )),
            );
        }
        _ => {
            let _ = write_reply(out, &Reply::Availability(AvailabilityReply::available()));
        }
    }
    true
}
