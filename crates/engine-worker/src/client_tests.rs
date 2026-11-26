use std::collections::BTreeMap;
use std::env::consts::EXE_SUFFIX;
use std::fs;

use dictation_types::{ErrorKind, Language, ModelId, ModelKind, PlatformTarget};

use super::*;
use crate::command::{isolated_backends, isolated_backends_for};

struct StubSpec(&'static str);

impl BackendSpec for StubSpec {
    fn engine_id(&self) -> ProviderId {
        ProviderId::new(self.0)
    }

    fn check(&self, _model: &ModelDescriptor) -> AppResult<()> {
        Ok(())
    }
}

fn stub_model(id: &str, engine: &str) -> ModelDescriptor {
    let model = ModelDescriptor {
        id: ModelId::new(id),
        name: id.to_owned(),
        kind: ModelKind::Asr,
        engine: ProviderId::new(engine),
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
        supported_languages: vec![Language::parse("is").unwrap()],
    };
    model.validate().unwrap();
    model
}

#[test]
fn isolated_backends_are_available_from_engine_specs_without_linking_an_engine() {
    assert!(isolated_backends(&BTreeMap::new()).is_empty());

    let expected = asr_local::built_in_backend_specs();
    assert!(!expected.is_empty());
    let commands: BTreeMap<ProviderId, WorkerCommand> = expected
        .iter()
        .map(|spec| (spec.engine_id(), WorkerCommand::new("engine-worker")))
        .collect();
    let backends = isolated_backends(&commands);
    assert_eq!(backends.len(), expected.len());
    for (backend, spec) in backends.iter().zip(expected.iter()) {
        assert_eq!(backend.engine_id(), spec.engine_id());
    }
}

#[test]
fn isolated_backends_for_routes_each_engine_to_its_own_command_and_omits_missing() {
    let specs: Vec<Arc<dyn BackendSpec>> = vec![
        Arc::new(StubSpec("engine-a")),
        Arc::new(StubSpec("engine-b")),
        Arc::new(StubSpec("engine-c")),
    ];
    let commands = BTreeMap::from([
        (
            ProviderId::new("engine-a"),
            WorkerCommand::new("no-such-folder/worker-a"),
        ),
        (
            ProviderId::new("engine-b"),
            WorkerCommand::new("no-such-folder/worker-b"),
        ),
        (
            ProviderId::new("unused-engine"),
            WorkerCommand::new("no-such-folder/worker-unused"),
        ),
    ]);

    let backends = isolated_backends_for(specs, &commands);
    let ids: Vec<ProviderId> = backends.iter().map(|backend| backend.engine_id()).collect();
    assert_eq!(
        ids,
        vec![ProviderId::new("engine-a"), ProviderId::new("engine-b")]
    );

    let mut tuning = RecognitionTuning::bundled().unwrap();
    tuning
        .execution_providers
        .insert("engine-a".to_owned(), "device-a".to_owned());
    tuning
        .execution_providers
        .insert("engine-b".to_owned(), "device-b".to_owned());
    let err_a = backends[0]
        .load(
            &stub_model("model-a", "engine-a"),
            Path::new(""),
            &tuning,
            &CancelToken::new(),
        )
        .err()
        .expect("missing worker-a fails to start");
    assert_eq!(err_a.kind, ErrorKind::AsrEngine, "{err_a}");
    assert!(err_a.message.contains("worker-a"), "{err_a}");
    assert!(!err_a.message.contains("worker-b"), "{err_a}");

    let err_b = backends[1]
        .load(
            &stub_model("model-b", "engine-b"),
            Path::new(""),
            &tuning,
            &CancelToken::new(),
        )
        .err()
        .expect("missing worker-b fails to start");
    assert_eq!(err_b.kind, ErrorKind::AsrEngine, "{err_b}");
    assert!(err_b.message.contains("worker-b"), "{err_b}");
    assert!(!err_b.message.contains("worker-a"), "{err_b}");
}

#[test]
fn worker_load_refuses_an_engine_missing_from_execution_providers() {
    let backend = WorkerBackend::new(
        Arc::new(StubSpec("unconfigured-engine")),
        WorkerCommand::new("no-such-folder/worker"),
    );
    let tuning = RecognitionTuning::bundled().unwrap();
    let err = backend
        .load(
            &stub_model("model-x", "unconfigured-engine"),
            Path::new(""),
            &tuning,
            &CancelToken::new(),
        )
        .err()
        .expect("unconfigured engine must be refused");
    assert_eq!(err.kind, ErrorKind::Validation, "{err}");
    assert!(err.message.contains("unconfigured-engine"), "{err}");
}

#[test]
fn worker_command_in_dir_finds_only_existing_files() {
    let dir = std::env::temp_dir().join(format!("worker-command-in-dir-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    let file = dir.join(format!("alpha{EXE_SUFFIX}"));
    fs::write(&file, b"").unwrap();
    fs::create_dir(dir.join(format!("folder{EXE_SUFFIX}"))).unwrap();

    assert_eq!(
        WorkerCommand::in_dir(&dir, "alpha"),
        Some(WorkerCommand::new(&file))
    );
    assert_eq!(WorkerCommand::in_dir(&dir, "missing"), None);
    assert_eq!(WorkerCommand::in_dir(&dir, "folder"), None);

    let _ = fs::remove_dir_all(&dir);
}
