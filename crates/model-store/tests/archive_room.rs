mod support;

use std::path::Path;

use dictation_api::ModelStore;
use dictation_types::{ErrorKind, ModelId};
use model_store::{ModelCatalog, ModelsConfig};
use serde_json::json;
use support::archive::{file, tar_bz2};
use support::server::{Reply, TestServer};
use support::{
    TempDir, catalog, file_entry, id, ignore, model_entry, never, store_tuned, test_overrides,
    tuning_with,
};

fn install_with_ratio(ratio: f64) -> (TestServer, Result<(), dictation_types::AppError>) {
    let server = TestServer::start();
    let archive = tar_bz2(&[file("model/weights.bin", &[3u8; 2_048])]);
    server.route("/pack.tar.bz2", Reply::file(&archive));
    let mut entry = file_entry("pack.tar.bz2", &archive, &[server.url("/pack.tar.bz2")]);
    entry["unpack"] = json!("tar.bz2");
    let mut overrides = test_overrides(1024);
    overrides["unpackedSizeRatio"] = json!(ratio);
    let root = TempDir::new("archive-room");
    let store = store_tuned(
        catalog(vec![model_entry("packed", vec![entry])]),
        root.path(),
        &tuning_with(overrides),
    );
    let result = store.install(&id("packed"), &ignore, &never()).map(|_| ());
    (server, result)
}

#[test]
fn an_archive_whose_content_would_not_fit_is_not_downloaded() {
    let (server, result) = install_with_ratio(1e15);
    let err = result.expect_err("there is no room for what it unpacks to");
    assert_eq!(err.kind, ErrorKind::Storage, "{err}");
    assert!(err.message.contains("not enough room"), "{err}");
    assert!(server.requests().is_empty(), "it was downloaded anyway");
}

#[test]
fn bundled_unpacked_size_ratio_covers_every_shipped_archive_model() {
    let config = ModelsConfig::bundled().expect("bundled config loads");
    let catalog_path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../model-catalog.json");
    let catalog = ModelCatalog::load(&catalog_path).expect("shipped catalog loads");

    let measured_unpacked: &[(&str, u64)] = &[
        ("qwen3-asr-0.6b-int8", 1_000_089_677),
        ("sense-voice-small-int8", 252_555_264),
        ("whisper-large-v3-turbo-int8", 1_059_135_488),
        ("whisper-small-int8", 1_378_263_040),
        ("parakeet-tdt-0.6b-v2-int8", 661_303_296),
    ];

    let archive_ids: Vec<&str> = catalog
        .entries()
        .iter()
        .filter(|entry| entry.files.iter().any(|file| file.unpack.is_some()))
        .map(|entry| entry.id.as_str())
        .collect();
    assert_eq!(
        archive_ids.len(),
        measured_unpacked.len(),
        "every shipped archive model must be covered: {archive_ids:?}"
    );

    for (model_id, unpacked_bytes) in measured_unpacked {
        let entry = catalog
            .get(&ModelId::new(*model_id))
            .unwrap_or_else(|| panic!("shipped archive model '{model_id}' missing"));
        let archive_bytes: u64 = entry
            .files
            .iter()
            .filter(|file| file.unpack.is_some())
            .map(|file| file.size_bytes)
            .sum();
        let estimated = config.download.unpacked_bytes(archive_bytes);
        assert!(
            estimated >= *unpacked_bytes,
            "model {model_id}: estimated unpacked {estimated} < measured {unpacked_bytes} \
             (archive {archive_bytes}, ratio {})",
            config.download.unpacked_size_ratio
        );
    }
}
