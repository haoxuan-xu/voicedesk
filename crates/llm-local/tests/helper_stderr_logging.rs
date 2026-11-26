//! Verifies that stderr output emitted by a local LLM helper subprocess is captured into the
//! `log` facade rather than lost when no terminal is attached.

use std::env;
use std::io::{BufRead, Write};
use std::process::ExitCode;
use std::sync::{Mutex, OnceLock};

use llm_local::{LlmLocalConfig, SubprocessCommand, SubprocessLlmEngine};

const CHILD_ENV: &str = "LLM_LOCAL_STDERR_TEST_CHILD";
const SENTINEL_LINE: &str = "helper-stderr-sentinel: simulated helper warning";

struct RecordingLogger {
    records: Mutex<Vec<(log::Level, String, String)>>,
}

impl RecordingLogger {
    fn global() -> &'static Self {
        static LOGGER: OnceLock<RecordingLogger> = OnceLock::new();
        LOGGER.get_or_init(|| RecordingLogger {
            records: Mutex::new(Vec::new()),
        })
    }

    fn snapshot(&self) -> Vec<(log::Level, String, String)> {
        self.records.lock().unwrap().clone()
    }
}

impl log::Log for RecordingLogger {
    fn enabled(&self, _metadata: &log::Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &log::Record<'_>) {
        self.records.lock().unwrap().push((
            record.level(),
            record.target().to_owned(),
            record.args().to_string(),
        ));
    }

    fn flush(&self) {}
}

fn run_child() -> ExitCode {
    eprintln!("{SENTINEL_LINE}");
    let _ = std::io::stderr().flush();
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout().lock();
    let mut line = String::new();
    if stdin.lock().read_line(&mut line).unwrap_or(0) == 0 {
        return ExitCode::SUCCESS;
    }
    let _ = writeln!(
        stdout,
        "{}{{\"type\":\"hello\",\"protocolVersion\":1}}",
        llm_local::wire::REPLY_PREFIX
    );
    let _ = stdout.flush();
    line.clear();
    if stdin.lock().read_line(&mut line).unwrap_or(0) == 0 {
        return ExitCode::SUCCESS;
    }
    let _ = writeln!(
        stdout,
        "{}{{\"type\":\"availability\",\"available\":true}}",
        llm_local::wire::REPLY_PREFIX
    );
    let _ = stdout.flush();
    ExitCode::SUCCESS
}

fn main() -> ExitCode {
    if env::var_os(CHILD_ENV).is_some() {
        return run_child();
    }

    log::set_logger(RecordingLogger::global()).expect("install test logger");
    log::set_max_level(log::LevelFilter::Trace);

    // SAFETY: single-threaded harness setup before spawning the child process.
    unsafe {
        env::set_var(CHILD_ENV, "1");
    }
    let me = env::current_exe().expect("current test executable");
    let config = LlmLocalConfig::bundled().unwrap();
    let engine = SubprocessLlmEngine::new(
        dictation_types::ProviderId::new("stderr-test-llm"),
        dictation_types::LlmCaps::new(true, true),
        SubprocessCommand::new(me),
        config,
    )
    .unwrap();
    let availability = engine.check_availability().unwrap();
    assert_eq!(availability, llm_local::Availability::Available);
    engine.shutdown();

    let logs = RecordingLogger::global().snapshot();
    let captured = logs.iter().any(|(_, _, msg)| msg.contains(SENTINEL_LINE));
    if !captured {
        eprintln!("FAIL: helper stderr line was not captured by log facade; saw {logs:?}");
        return ExitCode::FAILURE;
    }
    println!("test helper_stderr_is_forwarded_to_log_facade ... ok");
    ExitCode::SUCCESS
}
