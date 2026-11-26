use std::path::{Path, PathBuf};
use std::sync::Arc;

use asr_local::{BackendSpec, LocalAsrEngine, RecognitionTuning};
use dictation_api::{AsrEngine, Clock, ModelStore};
use dictation_types::{
    AppError, AppResult, CancelToken, DownloadProgress, Language, ModelDescriptor, ModelId,
    ModelInstallState, ModelKind, ModelStatus, PlatformTarget, ProviderId,
};
use engine_worker::{WorkerBackend, WorkerCommand};
use runtime::{FallbackAsrEngine, STAGE_ASR_FALLBACK};

use super::support::{FakeClock, ScriptedEngine, config, opts, succeed};

struct StubSpec;

impl BackendSpec for StubSpec {
    fn engine_id(&self) -> ProviderId {
        ProviderId::new("local-worker-test")
    }

    fn check(&self, _model: &ModelDescriptor) -> AppResult<()> {
        Ok(())
    }
}

struct ReadyStore(ModelDescriptor);

impl ModelStore for ReadyStore {
    fn list_catalog(&self) -> AppResult<Vec<ModelDescriptor>> {
        Ok(vec![self.0.clone()])
    }

    fn list_statuses(&self) -> AppResult<Vec<ModelStatus>> {
        Ok(vec![ModelStatus {
            descriptor: self.0.clone(),
            state: ModelInstallState::Installed {
                local_path: String::new(),
                loaded_in_memory: false,
            },
        }])
    }

    fn get_status(&self, id: &ModelId) -> AppResult<Option<ModelStatus>> {
        Ok((id == &self.0.id).then(|| ModelStatus {
            descriptor: self.0.clone(),
            state: ModelInstallState::Installed {
                local_path: String::new(),
                loaded_in_memory: false,
            },
        }))
    }

    fn install(
        &self,
        _id: &ModelId,
        _progress: &dyn Fn(&DownloadProgress),
        _cancel: &CancelToken,
    ) -> AppResult<ModelStatus> {
        Err(AppError::unsupported("unused"))
    }

    fn delete(&self, _id: &ModelId) -> AppResult<bool> {
        Ok(false)
    }

    fn discard_partial(&self, _id: &ModelId) -> AppResult<bool> {
        Ok(false)
    }

    fn import_local(&self, _id: &ModelId, _from: &Path) -> AppResult<ModelStatus> {
        Err(AppError::unsupported("unused"))
    }

    fn local_path(&self, id: &ModelId) -> AppResult<Option<PathBuf>> {
        Ok((id == &self.0.id).then(PathBuf::new))
    }

    fn mark_loaded(&self, _id: &ModelId, _loaded: bool) -> AppResult<()> {
        Ok(())
    }
}

#[test]
fn local_worker_failure_switches_to_fallback_engine() {
    let model = ModelDescriptor {
        id: ModelId::new("local-primary"),
        name: "Local Primary".to_owned(),
        kind: ModelKind::Asr,
        engine: ProviderId::new("local-worker-test"),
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
    let store = Arc::new(ReadyStore(model.clone())) as Arc<dyn ModelStore>;
    let clock = Arc::new(FakeClock::new(1_000));
    let mut tuning = RecognitionTuning::bundled().unwrap();
    tuning
        .execution_providers
        .insert("local-worker-test".to_owned(), "cpu".to_owned());
    let backend = Arc::new(WorkerBackend::new(
        Arc::new(StubSpec),
        WorkerCommand::new("no-such-folder/crashed-worker"),
    ));
    let primary: Arc<dyn AsrEngine> = Arc::new(
        LocalAsrEngine::new(
            backend,
            store,
            Arc::clone(&clock) as Arc<dyn Clock>,
            model,
            tuning,
        )
        .unwrap(),
    );
    let backup = ScriptedEngine::new("backup-asr", false, succeed("from backup"));
    let composite = FallbackAsrEngine::new(
        vec![primary, backup.as_dyn()],
        Arc::clone(&clock) as Arc<dyn Clock>,
        config(3, 60_000),
    )
    .unwrap();

    let transcript = composite
        .transcribe(&[0.25_f32, -0.25], opts())
        .expect("worker failure must fall back to backup engine");
    assert_eq!(transcript.raw_text, "from backup");
    assert_eq!(backup.transcribe_calls(), 1);
    assert_eq!(transcript.request_routes[0].stage, STAGE_ASR_FALLBACK);
}
