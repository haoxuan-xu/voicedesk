mod support;

use std::fs;

use dictation_api::ModelStore;
use dictation_types::{ErrorKind, ModelInstallState};
use model_store::LocalModelStore;
use serde_json::json;
use support::server::{Body, Reply, TestServer, unreachable_url};
use support::{
    TempDir, catalog, content, file_entry, id, ignore, model_entry, never, store_tuned, tuning_with,
};

const LEN: usize = 32 * 1024;

fn store_for(urls: &[String], bytes: &[u8], attempts: u32, root: &TempDir) -> LocalModelStore {
    let tuning = tuning_with(json!({
        "connectTimeoutMs": 5_000,
        "readTimeoutMs": 20_000,
        "bufferBytes": 1024,
        "attemptsPerAddress": attempts,
        "retryDelayMs": 0,
    }));
    store_tuned(
        catalog(vec![model_entry(
            "m",
            vec![file_entry("m.bin", bytes, urls)],
        )]),
        root.path(),
        &tuning,
    )
}

#[test]
fn wrong_content_length_reports_checksum_mismatch_and_falls_back_cleanly() {
    for delta in [288isize, -32isize] {
        let server = TestServer::start();
        let expected = content(LEN, 41);
        let remote_len = (LEN as isize + delta) as usize;
        let different = content(remote_len, 42);
        server.route("/m.bin", Reply::file(&different));

        let root = TempDir::new("wrong-length");
        let store = store_for(&[server.url("/m.bin")], &expected, 3, &root);
        let err = store.install(&id("m"), &ignore, &never()).unwrap_err();
        assert_eq!(
            err.kind,
            ErrorKind::ChecksumMismatch,
            "delta {delta}: {err}"
        );
        assert!(!err.retryable, "delta {delta}: {err}");
        assert_eq!(
            server.requests_for("/m.bin").len(),
            1,
            "mismatched file size should not retry the same URL"
        );
        assert_eq!(
            store.get_status(&id("m")).unwrap().unwrap().state,
            ModelInstallState::NotInstalled
        );
    }

    let server = TestServer::start();
    let expected = content(LEN, 43);
    let different = content(LEN + 288, 44);
    server.route("/stale.bin", Reply::file(&different));
    server.route("/pinned.bin", Reply::file(&expected));
    let root = TempDir::new("wrong-length-fallback");
    let store = store_for(
        &[server.url("/stale.bin"), server.url("/pinned.bin")],
        &expected,
        3,
        &root,
    );
    store
        .install(&id("m"), &ignore, &never())
        .expect("secondary address installs");
    let folder = store.local_path(&id("m")).unwrap().expect("installed");
    assert_eq!(fs::read(folder.join("m.bin")).unwrap(), expected);
    assert_eq!(server.requests_for("/stale.bin").len(), 1);
    assert_eq!(server.requests_for("/pinned.bin").len(), 1);
}

#[test]
fn wrong_content_range_total_reports_checksum_mismatch() {
    let server = TestServer::start();
    let expected = content(LEN, 45);
    server.route_in_turn(
        "/m.bin",
        vec![
            Reply::file_cut_after(&expected, 6_000),
            Body::new(&expected).claimed_total(LEN + 288).reply(),
        ],
    );

    let root = TempDir::new("wrong-range-total");
    let store = store_for(&[server.url("/m.bin")], &expected, 3, &root);
    let err = store.install(&id("m"), &ignore, &never()).unwrap_err();
    assert_eq!(err.kind, ErrorKind::ChecksumMismatch, "{err}");
    assert!(!err.retryable, "{err}");
    assert_eq!(server.requests_for("/m.bin").len(), 2);
}

#[test]
fn repeated_misplaced_partial_content_reports_model_store_error() {
    let server = TestServer::start();
    let expected = content(LEN, 46);
    let cut = Reply::file_cut_after(&expected, 4_000);
    let misplaced = Body::new(&expected).wrong_offset().reply();
    let mut replies = Vec::new();
    for _ in 0..10 {
        replies.push(cut.clone());
        replies.push(misplaced.clone());
    }
    server.route_in_turn("/m.bin", replies);

    let root = TempDir::new("resume-misplaced");
    let store = store_for(&[server.url("/m.bin")], &expected, 2, &root);
    let err = store.install(&id("m"), &ignore, &never()).unwrap_err();
    assert_eq!(err.kind, ErrorKind::ModelStore, "{err}");
    assert!(!err.retryable, "{err}");
}

#[test]
fn repeated_range_not_satisfiable_reports_model_store_error() {
    let server = TestServer::start();
    let expected = content(LEN, 47);
    let cut = Reply::file_cut_after(&expected, 4_000);
    let mut replies = Vec::new();
    for _ in 0..10 {
        replies.push(cut.clone());
        replies.push(Reply::Status(416));
    }
    server.route_in_turn("/m.bin", replies);

    let root = TempDir::new("resume-416");
    let store = store_for(&[server.url("/m.bin")], &expected, 2, &root);
    let err = store.install(&id("m"), &ignore, &never()).unwrap_err();
    assert_eq!(err.kind, ErrorKind::ModelStore, "{err}");
    assert!(!err.retryable, "{err}");
}

#[test]
fn missing_remote_file_statuses_report_not_found_without_retrying() {
    for status in [404, 410] {
        let server = TestServer::start();
        let expected = content(4_000, 48);
        server.route("/missing.bin", Reply::Status(status));

        let root = TempDir::new("not-found");
        let store = store_for(&[server.url("/missing.bin")], &expected, 3, &root);
        let err = store.install(&id("m"), &ignore, &never()).unwrap_err();
        assert_eq!(err.kind, ErrorKind::NotFound, "status {status}: {err}");
        assert!(!err.retryable, "status {status}: {err}");
        assert_eq!(server.requests_for("/missing.bin").len(), 1);
    }
}

#[test]
fn http_timeout_and_rate_limit_statuses_report_distinct_retryable_kinds() {
    for (status, expected_kind) in [
        (408, ErrorKind::Timeout),
        (504, ErrorKind::Timeout),
        (429, ErrorKind::RateLimited),
    ] {
        let server = TestServer::start();
        let expected = content(4_000, 49);
        server.route("/m.bin", Reply::Status(status));

        let root = TempDir::new("retryable-http");
        let store = store_for(&[server.url("/m.bin")], &expected, 2, &root);
        let err = store.install(&id("m"), &ignore, &never()).unwrap_err();
        assert_eq!(err.kind, expected_kind, "status {status}: {err}");
        assert!(err.retryable, "status {status}: {err}");
        assert_eq!(server.requests_for("/m.bin").len(), 2);
    }
}

#[test]
fn server_and_client_http_errors_report_model_store_with_matching_retryability() {
    for (status, expected_retryable, expected_attempts) in [
        (500, true, 2),
        (503, true, 2),
        (403, false, 1),
        (400, false, 1),
    ] {
        let server = TestServer::start();
        let expected = content(4_000, 50);
        server.route("/m.bin", Reply::Status(status));

        let root = TempDir::new("http-model-store");
        let store = store_for(&[server.url("/m.bin")], &expected, 2, &root);
        let err = store.install(&id("m"), &ignore, &never()).unwrap_err();
        assert_eq!(err.kind, ErrorKind::ModelStore, "status {status}: {err}");
        assert_eq!(err.retryable, expected_retryable, "status {status}: {err}");
        assert_eq!(server.requests_for("/m.bin").len(), expected_attempts);
    }
}

#[test]
fn connection_failure_and_truncated_stream_report_retryable_network_error() {
    let expected = content(4_000, 51);

    let root = TempDir::new("unreachable");
    let store = store_for(&[unreachable_url("/m.bin")], &expected, 1, &root);
    let err = store.install(&id("m"), &ignore, &never()).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Network, "{err}");
    assert!(err.retryable, "{err}");

    let server = TestServer::start();
    server.route("/m.bin", Reply::file_cut_after(&expected, 0));
    let root = TempDir::new("truncated");
    let store = store_for(&[server.url("/m.bin")], &expected, 2, &root);
    let err = store.install(&id("m"), &ignore, &never()).unwrap_err();
    assert_eq!(err.kind, ErrorKind::Network, "{err}");
    assert!(err.retryable, "{err}");
    assert_eq!(server.requests_for("/m.bin").len(), 2);
}
