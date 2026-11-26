use std::env::{self, consts::EXE_SUFFIX};
use std::fs;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::channel;

use asr_local::{BackendSpec, LlamaCppSpec, SherpaOnnxSpec};
use dictation_api::{AudioCaptureSession, HotkeySource, TextInjector};
use dictation_types::{
    AudioCaptureConfig, AudioDevice, HistoryEntry, HistoryId, HistoryQuery, HistoryStats,
    HotkeyBinding, HotkeyNotice, InsertMethod, InsertOutcome, ShortcutId,
};

use super::*;

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        let path =
            env::temp_dir().join(format!("voicedeck-workers-{label}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn workers_in_is_empty_when_no_worker_programs_exist() {
    let dir = TempDir::new("empty");
    assert!(workers_in(&dir.0).is_empty());
}

#[test]
fn workers_in_keeps_only_existing_worker_programs() {
    let dir = TempDir::new("present");
    let engine_worker = dir.0.join(format!("{ENGINE_WORKER_PROGRAM}{EXE_SUFFIX}"));
    let system_speech = dir.0.join(format!("{SYSTEM_SPEECH_PROGRAM}{EXE_SUFFIX}"));

    fs::write(&engine_worker, b"").unwrap();
    assert_eq!(
        workers_in(&dir.0),
        BTreeMap::from([
            (
                SherpaOnnxSpec::new().engine_id(),
                WorkerCommand::new(&engine_worker),
            ),
            (
                LlamaCppSpec::new().engine_id(),
                WorkerCommand::new(&engine_worker),
            ),
        ])
    );

    fs::write(&system_speech, b"").unwrap();
    assert_eq!(
        workers_in(&dir.0),
        BTreeMap::from([
            (
                SherpaOnnxSpec::new().engine_id(),
                WorkerCommand::new(&engine_worker),
            ),
            (
                LlamaCppSpec::new().engine_id(),
                WorkerCommand::new(&engine_worker),
            ),
            (
                ProviderId::new(SYSTEM_SPEECH_ENGINE),
                WorkerCommand::new(&system_speech),
            ),
        ])
    );

    fs::remove_file(&engine_worker).unwrap();
    assert_eq!(
        workers_in(&dir.0),
        BTreeMap::from([(
            ProviderId::new(SYSTEM_SPEECH_ENGINE),
            WorkerCommand::new(&system_speech),
        )])
    );
}

#[test]
fn workers_in_ignores_directories_with_worker_names() {
    let dir = TempDir::new("dirs");
    fs::create_dir(dir.0.join(format!("{ENGINE_WORKER_PROGRAM}{EXE_SUFFIX}"))).unwrap();
    fs::create_dir(dir.0.join(format!("{SYSTEM_SPEECH_PROGRAM}{EXE_SUFFIX}"))).unwrap();
    assert!(workers_in(&dir.0).is_empty());
}

#[test]
fn llm_helpers_in_keeps_only_existing_helper_files() {
    let dir = TempDir::new("llm-helpers");
    assert!(llm_helpers_in(&dir.0).is_empty());

    let system_helper = dir.0.join(format!("{SYSTEM_LLM_PROGRAM}{EXE_SUFFIX}"));
    let translate_helper = dir
        .0
        .join(format!("{SYSTEM_TRANSLATE_PROGRAM}{EXE_SUFFIX}"));
    let llama_helper = dir.0.join(format!("{LLAMA_CPP_LLM_PROGRAM}{EXE_SUFFIX}"));
    fs::create_dir(&system_helper).unwrap();
    fs::create_dir(&translate_helper).unwrap();
    fs::create_dir(&llama_helper).unwrap();
    assert!(llm_helpers_in(&dir.0).is_empty());
    fs::remove_dir(&system_helper).unwrap();
    fs::remove_dir(&translate_helper).unwrap();
    fs::remove_dir(&llama_helper).unwrap();

    fs::write(&llama_helper, b"").unwrap();
    assert_eq!(
        llm_helpers_in(&dir.0),
        BTreeMap::from([(
            ProviderId::new(LLAMA_CPP_LLM_ENGINE),
            SubprocessCommand::new(&llama_helper),
        )])
    );

    fs::write(&system_helper, b"").unwrap();
    fs::write(&translate_helper, b"").unwrap();
    assert_eq!(
        llm_helpers_in(&dir.0),
        BTreeMap::from([
            (
                ProviderId::new(LLAMA_CPP_LLM_ENGINE),
                SubprocessCommand::new(&llama_helper),
            ),
            (
                ProviderId::new(SYSTEM_LLM_ENGINE),
                SubprocessCommand::new(&system_helper),
            ),
            (
                ProviderId::new(SYSTEM_TRANSLATE_ENGINE),
                SubprocessCommand::new(&translate_helper),
            ),
        ])
    );
}

struct StubAudio;

impl AudioSource for StubAudio {
    fn list_devices(&self) -> AppResult<Vec<AudioDevice>> {
        Ok(Vec::new())
    }

    fn start_capture(
        &self,
        _config: AudioCaptureConfig,
    ) -> AppResult<Box<dyn AudioCaptureSession>> {
        Err(AppError::unsupported("not used in configure test"))
    }
}

struct StubInjector;

impl TextInjector for StubInjector {
    fn insert(&self, _text: &str, method: InsertMethod) -> AppResult<InsertOutcome> {
        Ok(InsertOutcome::success(method))
    }
}

struct StubHotkeys;

impl HotkeySource for StubHotkeys {
    fn register(&self, _binding: HotkeyBinding) -> AppResult<()> {
        Ok(())
    }

    fn unregister(&self, _id: &ShortcutId) -> AppResult<bool> {
        Ok(false)
    }

    fn clear(&self) -> AppResult<()> {
        Ok(())
    }

    fn list_bindings(&self) -> AppResult<Vec<HotkeyBinding>> {
        Ok(Vec::new())
    }

    fn listen(&self, _on_notice: Box<dyn FnMut(HotkeyNotice) + Send + 'static>) -> AppResult<()> {
        Ok(())
    }

    fn stop_listening(&self) -> AppResult<()> {
        Ok(())
    }
}

struct CountingHistoryStore {
    prune_calls: AtomicUsize,
    pruned_tx: Mutex<std::sync::mpsc::Sender<std::thread::ThreadId>>,
}

impl CountingHistoryStore {
    fn new() -> (Arc<Self>, std::sync::mpsc::Receiver<std::thread::ThreadId>) {
        let (tx, rx) = channel();
        (
            Arc::new(Self {
                prune_calls: AtomicUsize::new(0),
                pruned_tx: Mutex::new(tx),
            }),
            rx,
        )
    }

    fn prune_count(&self) -> usize {
        self.prune_calls.load(Ordering::SeqCst)
    }
}

impl HistoryStore for CountingHistoryStore {
    fn append(&self, _entry: HistoryEntry) -> AppResult<()> {
        Ok(())
    }

    fn get(&self, _id: &HistoryId) -> AppResult<Option<HistoryEntry>> {
        Ok(None)
    }

    fn update_final_text(&self, _id: &HistoryId, _text: &str) -> AppResult<Option<HistoryEntry>> {
        Ok(None)
    }

    fn search(&self, _query: &HistoryQuery) -> AppResult<Vec<HistoryEntry>> {
        Ok(Vec::new())
    }

    fn delete(&self, _id: &HistoryId) -> AppResult<bool> {
        Ok(false)
    }

    fn clear(&self) -> AppResult<()> {
        Ok(())
    }

    fn prune_expired_audio(&self, _cutoff_timestamp_ms: u64) -> AppResult<usize> {
        self.prune_calls.fetch_add(1, Ordering::SeqCst);
        let _ = self
            .pruned_tx
            .lock()
            .unwrap()
            .send(std::thread::current().id());
        Ok(0)
    }

    fn prune_expired_entries(&self, _cutoff_timestamp_ms: u64) -> AppResult<usize> {
        Ok(0)
    }

    fn stats(&self) -> AppResult<HistoryStats> {
        Ok(HistoryStats::default())
    }
}

#[test]
fn applying_settings_prunes_recordings_once_via_runtime() {
    let dir = TempDir::new("prune-once");
    let product = ProductConfig::from_json(PRODUCT_FILE).unwrap();
    let app_initial = crate::app_config().initial_settings;
    let catalog = ModelCatalog::from_json(CATALOG_FILE).unwrap();
    let models_config = product.package::<ModelsConfig>().unwrap();
    let models = Arc::new(
        LocalModelStore::new(
            catalog.clone(),
            dir.0.join("models"),
            &models_config.download,
            Vec::new(),
        )
        .unwrap(),
    );
    let (history, pruned_rx) = CountingHistoryStore::new();
    let runtime = DictationRuntime::start(
        RuntimeDeps {
            audio: Arc::new(StubAudio),
            system_audio: None,
            injector: Arc::new(StubInjector),
            hotkeys: Arc::new(StubHotkeys),
            models,
            secrets: None,
            catalog,
            workers: BTreeMap::new(),
            llm_helpers: BTreeMap::new(),
            llm_config: product.package::<LlmLocalConfig>().unwrap(),
            cloud_llm_config: product.package::<CloudLlmConfig>().unwrap(),
            cloud_config: product.package::<CloudAsrConfig>().unwrap(),
            pipeline_config: product.package::<PipelineConfig>().unwrap(),
            audio_config: product.package::<AudioConfig>().unwrap(),
            recognition: product.package::<RecognitionTuning>().unwrap(),
            config: product.package::<RuntimeConfig>().unwrap(),
            history: Some(Arc::clone(&history) as Arc<dyn HistoryStore>),
            recordings_dir: Some(dir.0.join("recordings")),
            learning: None,
            audio_muter: None,
            sound_cues: None,
        },
        Arc::new(|_| {}),
    );

    let mut saved =
        SavedDictation::for_new_user(&product, &app_initial, vec!["en".to_owned()]).unwrap();
    saved.paste_shortcut = Some("ctrl-shift-v".to_owned());
    let active_paste_shortcut = Mutex::new(PasteShortcut::Standard);
    let mut configured_shortcut = None;

    apply::apply_saved_settings(
        &product,
        DesktopPlatform::current(),
        None,
        &active_paste_shortcut,
        |_waits, shortcut| {
            configured_shortcut = Some(shortcut);
            Ok(())
        },
        Vec::new(),
        &runtime,
        &saved,
    )
    .unwrap();

    assert_eq!(configured_shortcut, Some(PasteShortcut::CtrlShiftV));
    assert_eq!(
        *active_paste_shortcut.lock().unwrap(),
        PasteShortcut::CtrlShiftV
    );

    let caller_thread = std::thread::current().id();
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let thread_id = pruned_rx
            .recv_timeout(remaining)
            .expect("runtime worker prunes recordings on configure");
        if thread_id != caller_thread {
            break;
        }
    }
    assert_eq!(history.prune_count(), 1);
}
