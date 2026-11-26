mod support;

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Mutex, OnceLock};
use std::thread;

use dictation_api::ModelStore;
use dictation_types::{CancelToken, ModelId};
use model_store::{LocalModelStore, ModelsConfig};
use support::{TempDir, catalog, content, file_entry, model_entry};

struct RecordingLogger {
    records: Mutex<Vec<(log::Level, String)>>,
}

impl RecordingLogger {
    fn global() -> &'static Self {
        static LOGGER: OnceLock<RecordingLogger> = OnceLock::new();
        LOGGER.get_or_init(|| RecordingLogger {
            records: Mutex::new(Vec::new()),
        })
    }

    fn init() {
        let _ = log::set_logger(Self::global());
        log::set_max_level(log::LevelFilter::Trace);
    }

    fn clear() {
        Self::global().records.lock().unwrap().clear();
    }

    fn snapshot() -> Vec<(log::Level, String)> {
        Self::global().records.lock().unwrap().clone()
    }
}

impl log::Log for RecordingLogger {
    fn enabled(&self, _metadata: &log::Metadata<'_>) -> bool {
        true
    }

    fn log(&self, record: &log::Record<'_>) {
        Self::global()
            .records
            .lock()
            .unwrap()
            .push((record.level(), record.args().to_string()));
    }

    fn flush(&self) {}
}

#[test]
fn failed_download_logs_error_chain_and_never_leaks_signed_query_parameters() {
    RecordingLogger::init();
    RecordingLogger::clear();

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        for _ in 0..4 {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let mut buf = [0u8; 2048];
            let read = stream.read(&mut buf).unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..read]);
            if req.starts_with("GET /start?") {
                let location = format!(
                    "http://{addr}/cdn/model.bin?signature=REDIRECT_SECRET_SIG_456&token=REDIRECT_TOK_789"
                );
                let resp = format!(
                    "HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                let _ = stream.write_all(resp.as_bytes());
            } else {
                let resp =
                    "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                let _ = stream.write_all(resp.as_bytes());
            }
        }
    });

    let bytes = content(256, 3);
    let signed_url =
        format!("http://{addr}/start?signature=INITIAL_SECRET_SIG_123&token=INITIAL_TOK_321");
    let entry = model_entry(
        "signed-model",
        vec![file_entry("weights.bin", &bytes, &[signed_url])],
    );
    let dir = TempDir::new("signed-download");
    let mut tuning = ModelsConfig::bundled().unwrap().download;
    tuning.attempts_per_address = 1;
    tuning.retry_delay_ms = 1;
    let store = LocalModelStore::new(
        catalog(vec![entry]),
        dir.path().to_path_buf(),
        &tuning,
        Vec::new(),
    )
    .unwrap();

    let err = store
        .install(&ModelId::new("signed-model"), &|_| {}, &CancelToken::new())
        .unwrap_err();
    drop(server);

    let logs = RecordingLogger::snapshot();
    let has_error_log = logs
        .iter()
        .any(|(level, msg)| *level == log::Level::Error && msg.contains("signed-model"));
    assert!(
        has_error_log,
        "expected an Error log mentioning the failed model download; got {logs:?}"
    );

    let forbidden = [
        "INITIAL_SECRET_SIG_123",
        "INITIAL_TOK_321",
        "REDIRECT_SECRET_SIG_456",
        "REDIRECT_TOK_789",
        "signature=",
    ];
    for needle in forbidden {
        assert!(
            !err.message.contains(needle),
            "error message leaked signed URL secret '{needle}': {}",
            err.message
        );
        for (_, msg) in &logs {
            assert!(
                !msg.contains(needle),
                "log entry leaked signed URL secret '{needle}': {msg}"
            );
        }
    }
}
