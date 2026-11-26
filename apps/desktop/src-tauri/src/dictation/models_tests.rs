use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use dictation_types::{
    AppError, AppResult, CancelToken, DownloadProgress, ErrorKind, ModelDescriptor, ModelFile,
    ModelId, ModelInstallState, ModelKind, ModelStatus, PlatformTarget, ProviderId,
};
use model_store::{LocalModelStore, ModelCatalog, ModelsConfig, current_platform};

use super::*;

const SAMPLE_BYTES: &[u8] = b"ok";
const SAMPLE_SHA256: &str = "2689367b205c16ce32ed4200942b8b8b1e262dfc70d9bc9fbc77c49699a4f1df";

struct TempFolder(PathBuf);

impl TempFolder {
    fn new(label: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "voicedeck-models-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempFolder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn status(id: &str, kind: ModelKind) -> ModelStatus {
    ModelStatus {
        descriptor: ModelDescriptor {
            id: ModelId::new(id),
            name: id.to_owned(),
            kind,
            engine: ProviderId::new("engine-a"),
            group: None,
            license: None,
            capabilities: Vec::new(),
            recommended_for: Vec::new(),
            files: Vec::new(),
            provided_by_system: true,
            runs_in_cloud: false,
            named_paths: Vec::new(),
            engine_settings: Vec::new(),
            supported_platforms: vec![PlatformTarget::MacosArm64],
            supported_languages: Vec::new(),
        },
        state: ModelInstallState::Installed {
            local_path: String::new(),
            loaded_in_memory: false,
        },
    }
}

fn descriptor(
    id: &str,
    name: &str,
    engine: &str,
    files: Vec<ModelFile>,
    provided_by_system: bool,
    runs_in_cloud: bool,
    platform: PlatformTarget,
) -> ModelDescriptor {
    ModelDescriptor {
        id: ModelId::new(id),
        name: name.to_owned(),
        kind: ModelKind::Asr,
        engine: ProviderId::new(engine),
        group: None,
        license: None,
        capabilities: Vec::new(),
        recommended_for: Vec::new(),
        files,
        provided_by_system,
        runs_in_cloud,
        named_paths: Vec::new(),
        engine_settings: Vec::new(),
        supported_platforms: vec![platform],
        supported_languages: Vec::new(),
    }
}

fn import_test_store(root: &TempFolder) -> LocalModelStore {
    let platform = current_platform().expect("supported test platform");
    let local = descriptor(
        "local-a",
        "Local A",
        "engine-a",
        vec![ModelFile {
            path: "weights.bin".to_owned(),
            size_bytes: 2,
            sha256: SAMPLE_SHA256.to_owned(),
            download_urls: vec!["https://example.invalid/weights.bin".to_owned()],
            unpack: None,
        }],
        false,
        false,
        platform,
    );
    let system = descriptor(
        "system-a",
        "System A",
        "engine-b",
        Vec::new(),
        true,
        false,
        platform,
    );
    let cloud = descriptor(
        "cloud-a",
        "Cloud A",
        "engine-c",
        Vec::new(),
        false,
        true,
        platform,
    );
    let catalog = ModelCatalog::new(vec![local, system, cloud]).unwrap();
    let config = ModelsConfig::bundled().unwrap();
    LocalModelStore::new(catalog, root.join("store"), &config.download, Vec::new()).unwrap()
}

struct BlockingPartialStore {
    descriptor: ModelDescriptor,
    state: Mutex<ModelInstallState>,
    started: (Mutex<bool>, Condvar),
    busy: AtomicBool,
    discard_calls: AtomicUsize,
}

impl BlockingPartialStore {
    fn new(id: &str, total_bytes: u64) -> Self {
        let platform = current_platform().expect("supported test platform");
        Self {
            descriptor: ModelDescriptor {
                id: ModelId::new(id),
                name: "Blocking Model".to_owned(),
                kind: ModelKind::Asr,
                engine: ProviderId::new("engine-a"),
                group: None,
                license: None,
                capabilities: Vec::new(),
                recommended_for: Vec::new(),
                files: vec![ModelFile {
                    path: "weights.bin".to_owned(),
                    size_bytes: total_bytes,
                    sha256: SAMPLE_SHA256.to_owned(),
                    download_urls: vec!["https://example.invalid/weights.bin".to_owned()],
                    unpack: None,
                }],
                provided_by_system: false,
                runs_in_cloud: false,
                named_paths: Vec::new(),
                engine_settings: Vec::new(),
                supported_platforms: vec![platform],
                supported_languages: Vec::new(),
            },
            state: Mutex::new(ModelInstallState::NotInstalled),
            started: (Mutex::new(false), Condvar::new()),
            busy: AtomicBool::new(false),
            discard_calls: AtomicUsize::new(0),
        }
    }

    fn wait_started(&self) {
        let (lock, condvar) = &self.started;
        let mut started = lock.lock().unwrap_or_else(PoisonError::into_inner);
        let deadline = Instant::now() + Duration::from_secs(5);
        while !*started {
            let remaining = deadline.saturating_duration_since(Instant::now());
            assert!(!remaining.is_zero(), "timed out waiting for install start");
            let (guard, _) = condvar
                .wait_timeout(started, remaining)
                .unwrap_or_else(PoisonError::into_inner);
            started = guard;
        }
    }
}

impl ModelStore for BlockingPartialStore {
    fn list_catalog(&self) -> AppResult<Vec<ModelDescriptor>> {
        Ok(vec![self.descriptor.clone()])
    }

    fn get_status(&self, id: &ModelId) -> AppResult<Option<ModelStatus>> {
        if id != &self.descriptor.id {
            return Ok(None);
        }
        Ok(Some(ModelStatus {
            descriptor: self.descriptor.clone(),
            state: self
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone(),
        }))
    }

    fn list_statuses(&self) -> AppResult<Vec<ModelStatus>> {
        Ok(vec![self.get_status(&self.descriptor.id)?.unwrap()])
    }

    fn install(
        &self,
        id: &ModelId,
        _progress: &dyn Fn(&DownloadProgress),
        cancel: &CancelToken,
    ) -> AppResult<ModelStatus> {
        assert_eq!(id, &self.descriptor.id);
        let total = self.descriptor.size_bytes();
        self.busy.store(true, Ordering::SeqCst);
        *self.state.lock().unwrap_or_else(PoisonError::into_inner) =
            ModelInstallState::Downloading {
                downloaded_bytes: total / 2,
                total_bytes: total,
            };
        {
            let (lock, condvar) = &self.started;
            *lock.lock().unwrap_or_else(PoisonError::into_inner) = true;
            condvar.notify_all();
        }
        while !cancel.is_cancelled() {
            thread::sleep(Duration::from_millis(5));
        }
        *self.state.lock().unwrap_or_else(PoisonError::into_inner) = ModelInstallState::Paused {
            downloaded_bytes: total / 2,
            total_bytes: total,
        };
        self.busy.store(false, Ordering::SeqCst);
        Err(AppError::cancelled("download paused"))
    }

    fn import_local(&self, _id: &ModelId, _path: &Path) -> AppResult<ModelStatus> {
        Err(AppError::unsupported("unused"))
    }

    fn local_path(&self, _id: &ModelId) -> AppResult<Option<PathBuf>> {
        Ok(None)
    }

    fn delete(&self, _id: &ModelId) -> AppResult<bool> {
        Ok(false)
    }

    fn discard_partial(&self, id: &ModelId) -> AppResult<bool> {
        if id != &self.descriptor.id {
            return Err(AppError::not_found("unknown model"));
        }
        if self.busy.load(Ordering::SeqCst) {
            return Err(AppError::already_exists("still downloading"));
        }
        self.discard_calls.fetch_add(1, Ordering::SeqCst);
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if matches!(*state, ModelInstallState::Paused { .. }) {
            *state = ModelInstallState::NotInstalled;
            return Ok(true);
        }
        Ok(false)
    }

    fn mark_loaded(&self, _id: &ModelId, _loaded: bool) -> AppResult<()> {
        Ok(())
    }
}

#[test]
fn speech_model_views_excludes_non_asr_entries() {
    let views = speech_model_views(&[
        status("speech-a", ModelKind::Asr),
        status("llm-a", ModelKind::Llm),
        status("vad-a", ModelKind::Vad),
    ]);
    let ids: Vec<String> = views
        .iter()
        .map(|view| {
            serde_json::to_value(view).unwrap()["id"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    assert_eq!(ids, ["speech-a"]);
}

#[test]
fn pause_keeps_partial_state_and_discard_clears_paused_and_active_downloads_without_lock_races() {
    let store = Arc::new(BlockingPartialStore::new("local-a", 1000));
    let installs = Arc::new(ActiveInstalls::default());

    let s1 = Arc::clone(&store);
    let i1 = Arc::clone(&installs);
    let handle = thread::spawn(move || run_model_install(&*s1, &i1, "local-a", &|_| {}));
    store.wait_started();
    installs.cancel("local-a");
    let paused_status = handle.join().unwrap().expect("pause returns paused status");
    assert_eq!(
        paused_status.state,
        ModelInstallState::Paused {
            downloaded_bytes: 500,
            total_bytes: 1000,
        }
    );
    assert_eq!(store.discard_calls.load(Ordering::SeqCst), 0);

    assert!(discard_model_partial(&*store, &installs, "local-a").unwrap());
    assert_eq!(
        store
            .get_status(&ModelId::new("local-a"))
            .unwrap()
            .unwrap()
            .state,
        ModelInstallState::NotInstalled
    );
    assert!(!discard_model_partial(&*store, &installs, "local-a").unwrap());

    *store
        .started
        .0
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = false;
    let s2 = Arc::clone(&store);
    let i2 = Arc::clone(&installs);
    let active_handle = thread::spawn(move || run_model_install(&*s2, &i2, "local-a", &|_| {}));
    store.wait_started();

    let discarded = discard_model_partial(&*store, &installs, "local-a")
        .expect("discard during active download succeeds cleanly");
    assert!(discarded);
    let after_cancel = active_handle
        .join()
        .unwrap()
        .expect("install returns final notInstalled status after cancel+discard");
    assert_eq!(after_cancel.state, ModelInstallState::NotInstalled);
    assert_eq!(
        store
            .get_status(&ModelId::new("local-a"))
            .unwrap()
            .unwrap()
            .state,
        ModelInstallState::NotInstalled
    );
}

#[test]
fn import_model_from_folder_succeeds_and_reports_distinct_failure_kinds() {
    let root = TempFolder::new("import");
    let store = import_test_store(&root);

    assert_eq!(
        ensure_importable_model(&store, &ModelId::new("unknown"))
            .unwrap_err()
            .kind,
        ErrorKind::NotFound
    );
    assert_eq!(
        ensure_importable_model(&store, &ModelId::new("system-a"))
            .unwrap_err()
            .kind,
        ErrorKind::Unsupported
    );
    assert_eq!(
        ensure_importable_model(&store, &ModelId::new("cloud-a"))
            .unwrap_err()
            .kind,
        ErrorKind::Unsupported
    );

    let empty = root.join("empty");
    fs::create_dir_all(&empty).unwrap();
    let err = import_model_from_folder(&store, &ModelId::new("local-a"), &empty).unwrap_err();
    assert_eq!(err.kind, ErrorKind::NotFound);

    let bad = root.join("bad");
    fs::create_dir_all(&bad).unwrap();
    fs::write(bad.join("weights.bin"), b"no").unwrap();
    let err = import_model_from_folder(&store, &ModelId::new("local-a"), &bad).unwrap_err();
    assert_eq!(err.kind, ErrorKind::ChecksumMismatch);

    let good = root.join("good");
    fs::create_dir_all(&good).unwrap();
    fs::write(good.join("weights.bin"), SAMPLE_BYTES).unwrap();
    let view = import_model_from_folder(&store, &ModelId::new("local-a"), &good).unwrap();
    let json = serde_json::to_value(&view).unwrap();
    assert_eq!(json["id"], "local-a");
    assert_eq!(json["state"], "installed");
    assert_eq!(json["files"], serde_json::json!(["weights.bin"]));

    store.mark_loaded(&ModelId::new("local-a"), true).unwrap();
    let err = import_model_from_folder(&store, &ModelId::new("local-a"), &good).unwrap_err();
    assert_eq!(err.kind, ErrorKind::AlreadyExists);
}

#[test]
fn saved_uses_model_detects_speech_and_llm_models() {
    let product = ProductConfig::from_json(PRODUCT_FILE).unwrap();
    let app_initial = crate::app_config().initial_settings;
    let mut saved =
        SavedDictation::for_new_user(&product, &app_initial, vec!["en".to_owned()]).unwrap();
    saved.local_model = Some(" local-a ".to_owned());
    saved.fallbacks = vec![saved::SavedFallback::Local {
        model_id: " local-fallback ".to_owned(),
    }];
    saved.llm_model = Some(" qwen3.5-4b-q4-k-m ".to_owned());
    saved.translation_llm_model = Some("hy-mt2-1.8b-q4-k-m".to_owned());
    saved.ask_llm_model = Some("ask-llm".to_owned());

    assert!(saved_uses_model(&saved, "local-a"));
    assert!(saved_uses_model(&saved, "local-fallback"));
    assert!(saved_uses_model(&saved, "qwen3.5-4b-q4-k-m"));
    assert!(saved_uses_model(&saved, "hy-mt2-1.8b-q4-k-m"));
    assert!(saved_uses_model(&saved, "ask-llm"));
    assert!(!saved_uses_model(&saved, "other"));
    assert!(!saved_uses_model(&saved, "   "));
}

#[test]
fn reapply_if_model_used_with_applies_for_local_or_llm_and_absorbs_apply_errors() {
    let product = ProductConfig::from_json(PRODUCT_FILE).unwrap();
    let mut legacy: SavedDictation = serde_json::from_value(serde_json::json!({
        "languages": ["en"],
        "engine": "cloud",
        "localModel": null,
        "fallbacks": [
            { "engine": "local", "modelId": "local-b" }
        ],
        "microphone": null,
        "insertMethod": "paste-with-clipboard-restore",
        "pasteRestoreWaits": {
            "quietAfterReadMs": null,
            "unreadTimeoutMs": null,
            "afterFailedPasteMs": null
        },
        "modelIdleUnloadSecs": null,
        "hotkeys": [
            {
                "id": "dictate",
                "modifiers": ["fn"],
                "key": null,
                "triggerMode": "toggle-on-press"
            }
        ],
        "removeFillers": false,
        "customFillers": []
    }))
    .unwrap();
    legacy.fill_missing_defaults(&product, DesktopPlatform::Macos);

    let mut calls = 0usize;
    assert!(!reapply_if_model_used_with(None, "local-b", |_| {
        calls += 1;
        Ok(())
    }));
    assert!(!reapply_if_model_used_with(Some(&legacy), "other", |_| {
        calls += 1;
        Ok(())
    }));
    assert_eq!(calls, 0);

    let mut saw_translate_hotkey = false;
    assert!(reapply_if_model_used_with(
        Some(&legacy),
        "local-b",
        |saved| {
            calls += 1;
            saw_translate_hotkey = saved
                .hotkeys
                .iter()
                .any(|hotkey| hotkey.id == super::saved::TRANSLATE_SHORTCUT_ID);
            assert!(saved.paste_shortcut.is_some());
            Ok(())
        }
    ));
    assert_eq!(calls, 1);
    assert!(saw_translate_hotkey);

    assert!(!reapply_if_model_used_with(
        Some(&legacy),
        "local-b",
        |_| {
            calls += 1;
            Err(AppError::validation("broken saved settings"))
        }
    ));
    assert_eq!(calls, 2);
}
