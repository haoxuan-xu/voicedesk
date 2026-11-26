//! Real-model integration tests for the `llama-cpp-llm` helper subprocess covering streaming,
//! non-streaming reuse, token-limit truncation reporting, and mid-stream interruption recovery.
//!
//! Marked `#[ignore]` for default test runs; pass `LLAMA_CPP_LLM_MODEL` (and optionally
//! `LLAMA_CPP_LLM_HELPER`, `LLAMA_CPP_LLM_FAMILY`, `LLAMA_CPP_LLM_DISABLE_THINKING`) and run with
//! `--ignored --nocapture`.

use std::env;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use dictation_api::LlmEngine;
use dictation_types::{ErrorKind, LlmCaps, LlmMessage, LlmRequest, ProviderId};
use llm_local::{Availability, LlmLocalConfig, SubprocessCommand, SubprocessLlmEngine};

const ENV_HELPER: &str = "LLAMA_CPP_LLM_HELPER";
const ENV_MODEL: &str = "LLAMA_CPP_LLM_MODEL";
const ENV_FAMILY: &str = "LLAMA_CPP_LLM_FAMILY";
const ENV_DISABLE_THINKING: &str = "LLAMA_CPP_LLM_DISABLE_THINKING";
const ENV_DEVICE: &str = "LLAMA_CPP_LLM_DEVICE";
const ENV_GPU_LAYERS: &str = "LLAMA_CPP_LLM_GPU_LAYERS";
const ENV_CONTEXT_LENGTH: &str = "LLAMA_CPP_LLM_CONTEXT_LENGTH";
const ENV_BATCH_SIZE: &str = "LLAMA_CPP_LLM_BATCH_SIZE";
const ENV_THREADS: &str = "LLAMA_CPP_LLM_THREADS";

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .to_path_buf()
}

fn require_file_env(var: &str, hint: &str) -> PathBuf {
    let raw = env::var_os(var).unwrap_or_else(|| panic!("{var} must be set ({hint})"));
    assert!(!raw.is_empty(), "{var} must not be empty ({hint})");
    let path = PathBuf::from(raw);
    if path.is_file() {
        return path;
    }
    if path.is_relative() {
        let from_workspace = workspace_root().join(&path);
        if from_workspace.is_file() {
            return from_workspace;
        }
    }
    panic!(
        "{var} does not point to an existing file: {}",
        path.display()
    );
}

fn resolve_helper_path() -> PathBuf {
    if env::var_os(ENV_HELPER).is_some() {
        return require_file_env(
            ENV_HELPER,
            "build with `cargo build -p llm-local --features llama-cpp --bin llama-cpp-llm` and set LLAMA_CPP_LLM_HELPER",
        );
    }
    #[cfg(feature = "llama-cpp")]
    {
        PathBuf::from(env!("CARGO_BIN_EXE_llama-cpp-llm"))
    }
    #[cfg(not(feature = "llama-cpp"))]
    {
        panic!(
            "enable `--features llama-cpp` or set {ENV_HELPER} to the compiled llama-cpp-llm binary"
        );
    }
}

fn real_model_command(helper: PathBuf, model: PathBuf) -> SubprocessCommand {
    let default_device = if cfg!(target_os = "macos") {
        "metal"
    } else {
        "cpu"
    };
    let default_gpu_layers = if cfg!(target_os = "macos") {
        "999"
    } else {
        "0"
    };
    let family = env::var(ENV_FAMILY).unwrap_or_else(|_| "qwen3.5".to_owned());
    let device = env::var(ENV_DEVICE).unwrap_or_else(|_| default_device.to_owned());
    let gpu_layers = env::var(ENV_GPU_LAYERS).unwrap_or_else(|_| default_gpu_layers.to_owned());
    let context_length = env::var(ENV_CONTEXT_LENGTH).unwrap_or_else(|_| "2048".to_owned());
    let batch_size = env::var(ENV_BATCH_SIZE).unwrap_or_else(|_| "32".to_owned());
    let threads = env::var(ENV_THREADS).unwrap_or_else(|_| "4".to_owned());
    let disable_thinking = env::var(ENV_DISABLE_THINKING)
        .map(|v| v.eq_ignore_ascii_case("true") || v == "1")
        .unwrap_or(family == "qwen3.5");

    let mut args = vec![
        "--model".to_owned(),
        model.to_string_lossy().into_owned(),
        "--family".to_owned(),
        family,
        "--context-length".to_owned(),
        context_length,
        "--batch-size".to_owned(),
        batch_size,
        "--gpu-layers".to_owned(),
        gpu_layers,
        "--device".to_owned(),
        device,
        "--threads".to_owned(),
        threads,
    ];
    if disable_thinking {
        args.push("--disable-thinking".to_owned());
    }
    SubprocessCommand::new(helper).with_args(args)
}

#[test]
#[ignore = "requires LLAMA_CPP_LLM_MODEL (and optional LLAMA_CPP_LLM_HELPER)"]
fn real_model_handshake_availability_and_streaming_completion() {
    let helper = resolve_helper_path();
    let model = require_file_env(
        ENV_MODEL,
        "set LLAMA_CPP_LLM_MODEL to a local GGUF model path",
    );

    let config = LlmLocalConfig::bundled()
        .expect("bundled llm-local config")
        .for_model_load();
    let engine = Arc::new(
        SubprocessLlmEngine::new(
            ProviderId::new("llama-cpp"),
            LlmCaps::new(true, true),
            real_model_command(helper, model),
            config,
        )
        .expect("valid subprocess engine"),
    );

    let avail_started = Instant::now();
    let availability = engine
        .check_availability()
        .expect("handshake and availability check should succeed");
    let avail_ms = avail_started.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(availability, Availability::Available);
    eprintln!("llama-cpp-llm availability: {availability:?} ({avail_ms:.1} ms)");

    let mut stream_req = LlmRequest::new(vec![
        LlmMessage::system(
            "You are a dictation proofreader. Fix only spelling or typo errors in the user's sentence. Do not add explanations. Output only the corrected sentence.",
        ),
        LlmMessage::user("Tomorow morning we will meet at the conferance room."),
    ]);
    stream_req.stream = Some(true);
    stream_req.temperature = Some(0.0);
    stream_req.max_tokens = Some(256);

    let stream_started = Instant::now();
    let chunks = engine
        .complete(stream_req)
        .expect("streaming completion starts")
        .collect::<Result<Vec<_>, _>>()
        .expect("streaming completion finishes cleanly");
    let stream_ms = stream_started.elapsed().as_secs_f64() * 1000.0;

    let (last, deltas) = chunks
        .split_last()
        .expect("completion must emit a terminating final chunk");
    assert!(last.is_final, "last chunk must be marked final");
    assert!(
        last.delta.is_empty(),
        "final terminating chunk must carry an empty delta"
    );
    assert!(
        !last.truncated,
        "normal completion must not report truncated"
    );
    let usage = last
        .usage
        .expect("llama-cpp-llm must report token usage on completion");
    assert!(usage.prompt_tokens > 0);
    assert!(usage.completion_tokens > 0);
    assert_eq!(
        usage.total_tokens,
        usage.prompt_tokens + usage.completion_tokens
    );

    let mut text = String::new();
    for chunk in deltas {
        assert!(!chunk.is_final);
        assert_eq!(chunk.usage, None);
        text.push_str(&chunk.delta);
    }
    assert!(!text.trim().is_empty());
    eprintln!(
        "llama-cpp-llm streaming ({stream_ms:.1} ms): {} delta chunk(s), usage={usage:?}, reply={text:?}",
        deltas.len()
    );

    let mut non_stream_req = LlmRequest::new(vec![
        LlmMessage::system("Reply with only the single word OK."),
        LlmMessage::user("Confirm."),
    ]);
    non_stream_req.stream = Some(false);

    let reuse_started = Instant::now();
    let non_stream_chunks = engine
        .complete(non_stream_req)
        .expect("non-streaming completion starts on reused helper")
        .collect::<Result<Vec<_>, _>>()
        .expect("non-streaming completion finishes cleanly");
    let reuse_ms = reuse_started.elapsed().as_secs_f64() * 1000.0;

    let (ns_last, ns_deltas) = non_stream_chunks
        .split_last()
        .expect("non-streaming completion must emit final chunk");
    assert!(ns_last.is_final);
    assert!(ns_deltas.len() <= 1);
    let ns_usage = ns_last
        .usage
        .expect("non-streaming completion must report usage");
    assert!(ns_usage.prompt_tokens > 0 && ns_usage.completion_tokens > 0);
    let ns_text: String = ns_deltas.iter().map(|c| c.delta.as_str()).collect();
    assert!(!ns_text.trim().is_empty());
    eprintln!(
        "llama-cpp-llm non-streaming reuse ({reuse_ms:.1} ms): {} chunk(s), usage={ns_usage:?}, reply={ns_text:?}",
        ns_deltas.len()
    );

    let mut capped_req = LlmRequest::new(vec![
        LlmMessage::system("List ten distinct fruits separated by commas."),
        LlmMessage::user("Go."),
    ]);
    capped_req.stream = Some(true);
    capped_req.temperature = Some(0.2);
    capped_req.max_tokens = Some(4);

    let capped = engine
        .complete_text(capped_req)
        .expect("temperature-sampled capped completion succeeds");
    let capped_usage = capped.usage.expect("capped completion must report usage");
    assert!(capped_usage.prompt_tokens > 0);
    assert!(capped_usage.completion_tokens <= 4);
    assert!(
        capped.truncated,
        "hitting max_tokens=4 on a ten-fruit list must report truncated"
    );
    eprintln!(
        "llama-cpp-llm capped sampling: usage={capped_usage:?}, truncated={}, reply={:?}",
        capped.truncated, capped.text
    );

    let mut long_req = LlmRequest::new(vec![
        LlmMessage::system("Write a detailed multi-paragraph essay."),
        LlmMessage::user("Count from 1 to 200 in words, one number per line."),
    ]);
    long_req.stream = Some(true);
    long_req.temperature = Some(0.0);
    long_req.max_tokens = Some(512);

    let cancel_engine = Arc::clone(&engine);
    let mut stream = engine.complete(long_req).expect("long completion starts");
    let first_chunk = stream
        .next()
        .expect("expected first chunk before interrupt")
        .expect("first chunk should succeed");
    assert!(!first_chunk.is_final);

    let interrupter = thread::spawn(move || {
        cancel_engine.interrupt();
    });
    let mut saw_cancelled = false;
    for item in stream {
        if let Err(err) = item {
            assert_eq!(err.kind, ErrorKind::Cancelled, "unexpected error: {err}");
            saw_cancelled = true;
            break;
        }
    }
    interrupter.join().expect("interrupter thread");
    assert!(saw_cancelled);

    let recovery_started = Instant::now();
    let recovery = engine
        .check_availability()
        .expect("fresh helper should recover after cancellation");
    assert_eq!(recovery, Availability::Available);
    assert!(recovery_started.elapsed() < Duration::from_secs(60));

    engine.shutdown();
}
