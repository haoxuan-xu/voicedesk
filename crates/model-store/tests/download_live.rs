mod support;

use std::cell::RefCell;
use std::fs::File;
use std::io::Read;
use std::path::PathBuf;

use dictation_api::ModelStore;
use dictation_types::{CancelToken, InstallPhase, ModelDescriptor, ModelId, ModelInstallState};
use model_store::{LocalModelStore, ModelCatalog, ModelsConfig};
use sha2::{Digest, Sha256};
use support::TempDir;

fn shipped_catalog_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../model-catalog.json")
}

fn sha256_of_path(path: &std::path::Path) -> String {
    let mut file = File::open(path).expect("open downloaded file");
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer).expect("read downloaded file");
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[test]
#[ignore = "requires network access"]
fn shipped_qwen3_asr_1_7b_mmproj_installs_and_verifies_end_to_end() {
    let shipped = ModelCatalog::load(&shipped_catalog_path()).expect("load shipped catalog");
    let model_id = ModelId::new("qwen3-asr-1.7b-q8-0");
    let full = shipped
        .get(&model_id)
        .expect("qwen3-asr-1.7b-q8-0 must exist in shipped catalog");
    let mmproj_path = full
        .named_path("mmproj")
        .expect("qwen3-asr-1.7b-q8-0 must declare an mmproj namedPath");
    let mmproj_file = full
        .files
        .iter()
        .find(|file| file.path == mmproj_path)
        .expect("mmproj file must exist in model files")
        .clone();

    let mmproj_only = ModelDescriptor {
        files: vec![mmproj_file.clone()],
        named_paths: vec![("mmproj".to_owned(), mmproj_file.path.clone())],
        ..full.clone()
    };
    let catalog = ModelCatalog::new(vec![mmproj_only]).expect("valid single-file catalog");
    let config = ModelsConfig::bundled().expect("load bundled model-store config");
    let root = TempDir::new("live-qwen3-asr-mmproj");
    let store = LocalModelStore::new(
        catalog,
        root.path().to_path_buf(),
        &config.download,
        Vec::new(),
    )
    .expect("create local model store");

    let seen_downloading = RefCell::new(false);
    let seen_verifying = RefCell::new(false);
    let last_progress = RefCell::new((0u64, 0u64));

    let status = store
        .install(
            &model_id,
            &|progress| {
                assert_eq!(progress.model_id, model_id);
                assert_eq!(progress.file_path, mmproj_file.path);
                assert_eq!(progress.total_bytes, mmproj_file.size_bytes);
                match progress.phase {
                    InstallPhase::Downloading => *seen_downloading.borrow_mut() = true,
                    InstallPhase::Verifying => *seen_verifying.borrow_mut() = true,
                    InstallPhase::Unpacking => {}
                }
                *last_progress.borrow_mut() = (progress.downloaded_bytes, progress.total_bytes);
            },
            &CancelToken::new(),
        )
        .expect("install mmproj from shipped catalog");

    assert!(
        matches!(
            status.state,
            ModelInstallState::Installed {
                loaded_in_memory: false,
                ..
            }
        ),
        "unexpected state: {:?}",
        status.state
    );
    assert!(*seen_downloading.borrow(), "expected Downloading phase");
    assert!(*seen_verifying.borrow(), "expected Verifying phase");
    assert_eq!(
        *last_progress.borrow(),
        (mmproj_file.size_bytes, mmproj_file.size_bytes)
    );

    let installed_dir = store
        .local_path(&model_id)
        .expect("query installed path")
        .expect("mmproj must be installed");
    let installed_file = installed_dir.join(&mmproj_file.path);
    let metadata = std::fs::metadata(&installed_file).expect("stat installed mmproj");
    assert_eq!(metadata.len(), mmproj_file.size_bytes);
    assert_eq!(sha256_of_path(&installed_file), mmproj_file.sha256);
}
