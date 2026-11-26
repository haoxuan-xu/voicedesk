//! Verifies that stderr output emitted by a worker subprocess is captured into the `log` facade
//! instead of being lost when the parent has no attached terminal.

use std::env;
use std::io::{BufRead, Write};
use std::path::Path;
use std::process::ExitCode;
use std::sync::{Arc, Mutex, OnceLock};

use asr_local::{BackendSpec, ModelBackend, RecognitionTuning};
use dictation_types::{
    AppResult, CancelToken, Language, ModelDescriptor, ModelId, ModelKind, PlatformTarget,
    ProviderId,
};
use engine_worker::{WorkerBackend, WorkerCommand};

const CHILD_ENV: &str = "ENGINE_WORKER_STDERR_TEST_CHILD";
const SENTINEL_LINE: &str = "worker-stderr-sentinel: simulated native diagnostic";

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

struct StubSpec;

impl BackendSpec for StubSpec {
    fn engine_id(&self) -> ProviderId {
        ProviderId::new("stderr-test-engine")
    }

    fn check(&self, _model: &ModelDescriptor) -> AppResult<()> {
        Ok(())
    }
}

fn run_child() -> ExitCode {
    eprintln!("{SENTINEL_LINE}");
    let _ = std::io::stderr().flush();
    let stdin = std::io::stdin();
    let mut line = String::new();
    let _ = stdin.lock().read_line(&mut line);
    let mut stdout = std::io::stdout().lock();
    let _ = writeln!(
        stdout,
        "engine-worker-reply {{\"failed\":{{\"kind\":\"asr\",\"message\":\"expected child shutdown\",\"retryable\":false}}}}"
    );
    let _ = stdout.flush();
    ExitCode::SUCCESS
}

fn test_descriptor() -> ModelDescriptor {
    let model = ModelDescriptor {
        id: ModelId::new("stderr-test-model"),
        name: "Stderr Test".to_owned(),
        kind: ModelKind::Asr,
        engine: ProviderId::new("stderr-test-engine"),
        group: None,
        license: None,
        capabilities: Vec::new(),
        recommended_for: Vec::new(),
        files: Vec::new(),
        provided_by_system: true,
        runs_in_cloud: false,
        named_paths: Vec::new(),
        engine_settings: vec![
            ("sampleRateHz".to_owned(), "16000".to_owned()),
            ("languageMixing".to_owned(), "one".to_owned()),
        ],
        supported_platforms: PlatformTarget::ALL.to_vec(),
        supported_languages: vec![Language::parse("en").unwrap()],
    };
    model.validate().unwrap();
    model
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
    let backend = WorkerBackend::new(Arc::new(StubSpec), WorkerCommand::new(me));
    let mut tuning = RecognitionTuning::bundled().unwrap();
    tuning
        .execution_providers
        .insert("stderr-test-engine".to_owned(), "cpu".to_owned());
    let err = backend
        .load(
            &test_descriptor(),
            Path::new(""),
            &tuning,
            &CancelToken::new(),
        )
        .err()
        .expect("child replied with expected error");
    assert!(
        err.message.contains("expected child shutdown"),
        "child should have run and replied; got {err}"
    );

    let logs = RecordingLogger::global().snapshot();
    let captured = logs.iter().any(|(_, _, msg)| msg.contains(SENTINEL_LINE));
    if !captured {
        eprintln!("FAIL: worker stderr line was not captured by log facade; saw {logs:?}");
        return ExitCode::FAILURE;
    }
    println!("test worker_stderr_is_forwarded_to_log_facade ... ok");
    ExitCode::SUCCESS
}
