mod support;

use std::fs;
use std::time::{Duration, Instant};

use dictation_api::ModelStore;
use dictation_types::ErrorKind;
use serde_json::json;
use support::server::{Body, TestServer};
use support::{
    TempDir, catalog, content, file_entry, id, ignore, model_entry, never, store_tuned,
    test_overrides, tuning_with,
};

#[test]
fn slow_download_exceeding_read_timeout_completes_without_reconnecting() {
    let server = TestServer::start();
    let bytes = content(10 * 1024, 131);
    server.route(
        "/slow.bin",
        Body::new(&bytes)
            .without_ranges()
            .slowly(1024, Duration::from_millis(80))
            .reply(),
    );

    let root = TempDir::new("timeout-slow");
    let read_timeout_ms = 350;
    let mut overrides = test_overrides(1024);
    overrides["readTimeoutMs"] = json!(read_timeout_ms);
    overrides["attemptsPerAddress"] = json!(3);
    let store = store_tuned(
        catalog(vec![model_entry(
            "m",
            vec![file_entry("m.bin", &bytes, &[server.url("/slow.bin")])],
        )]),
        root.path(),
        &tuning_with(overrides),
    );

    let started = Instant::now();
    store
        .install(&id("m"), &ignore, &never())
        .expect("slow download completes");
    assert!(
        started.elapsed() > Duration::from_millis(read_timeout_ms),
        "expected total download time ({:?}) to exceed read timeout ({read_timeout_ms}ms)",
        started.elapsed()
    );
    assert_eq!(
        server.requests_for("/slow.bin").len(),
        1,
        "slow download should finish in a single connection"
    );

    let folder = store.local_path(&id("m")).unwrap().expect("installed");
    assert_eq!(fs::read(folder.join("m.bin")).unwrap(), bytes);
}

#[test]
fn stalled_download_exceeding_read_timeout_fails_with_timeout() {
    let server = TestServer::start();
    let bytes = content(32 * 1024, 132);
    server.route(
        "/stall.bin",
        Body::new(&bytes)
            .without_ranges()
            .stall_after(4_096, Duration::from_secs(5))
            .reply(),
    );

    let root = TempDir::new("timeout-stall");
    let mut overrides = test_overrides(1024);
    overrides["readTimeoutMs"] = json!(250);
    overrides["attemptsPerAddress"] = json!(1);
    let store = store_tuned(
        catalog(vec![model_entry(
            "m",
            vec![file_entry("m.bin", &bytes, &[server.url("/stall.bin")])],
        )]),
        root.path(),
        &tuning_with(overrides),
    );

    let started = Instant::now();
    let err = store
        .install(&id("m"), &ignore, &never())
        .expect_err("stalled download must time out");
    assert_eq!(err.kind, ErrorKind::Timeout, "{err}");
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "install waited {:?} instead of failing at read timeout",
        started.elapsed()
    );
    assert_eq!(server.requests_for("/stall.bin").len(), 2);
    assert_eq!(store.local_path(&id("m")).unwrap(), None);
}
