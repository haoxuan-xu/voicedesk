use std::env;
use std::fs;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::channel;

use dictation_api::{AudioCaptureSession, HotkeySource, TextInjector};
use dictation_types::{
    AudioCaptureConfig, AudioDevice, HistoryEntry, HistoryId, HistoryQuery, HistoryStats,
    HotkeyBinding, HotkeyNotice, InsertMethod, InsertOutcome, ShortcutId,
};

use super::saved::SavedHotkey;
use super::*;

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = env::temp_dir().join(format!(
            "voicedeck-assembly-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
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

struct StubAudio;

impl AudioSource for StubAudio {
    fn list_devices(&self) -> AppResult<Vec<AudioDevice>> {
        Ok(Vec::new())
    }

    fn start_capture(
        &self,
        _config: AudioCaptureConfig,
    ) -> AppResult<Box<dyn AudioCaptureSession>> {
        Err(AppError::unsupported("not used in assembly test"))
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
    pruned_tx: Mutex<std::sync::mpsc::Sender<()>>,
}

impl CountingHistoryStore {
    fn new() -> (Arc<Self>, std::sync::mpsc::Receiver<()>) {
        let (tx, rx) = channel();
        (
            Arc::new(Self {
                pruned_tx: Mutex::new(tx),
            }),
            rx,
        )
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
        let _ = self.pruned_tx.lock().unwrap().send(());
        Ok(0)
    }

    fn prune_expired_entries(&self, _cutoff_timestamp_ms: u64) -> AppResult<usize> {
        Ok(0)
    }

    fn stats(&self) -> AppResult<HistoryStats> {
        Ok(HistoryStats::default())
    }
}

struct RecordingGlobeGuard {
    events: Mutex<Vec<&'static str>>,
    fail_hold: bool,
}

impl RecordingGlobeGuard {
    fn new(fail_hold: bool) -> Self {
        Self {
            events: Mutex::new(Vec::new()),
            fail_hold,
        }
    }

    fn events(&self) -> Vec<&'static str> {
        self.events.lock().unwrap().clone()
    }
}

impl GlobeGuard for RecordingGlobeGuard {
    fn hold(&self) -> AppResult<()> {
        self.events.lock().unwrap().push("hold");
        if self.fail_hold {
            Err(AppError::internal("simulated globe hold failure"))
        } else {
            Ok(())
        }
    }

    fn release(&self) {
        self.events.lock().unwrap().push("release");
    }
}

fn start_minimal_runtime(
    dir: &TempDir,
    product: &ProductConfig,
    catalog: ModelCatalog,
    history: Option<Arc<dyn HistoryStore>>,
) -> DictationRuntime {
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
    DictationRuntime::start(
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
            history,
            recordings_dir: Some(dir.0.join("recordings")),
            learning: None,
            audio_muter: None,
            sound_cues: None,
        },
        Arc::new(|_| {}),
    )
}

#[test]
fn applying_settings_controls_globe_guard_and_survives_hold_failure() {
    let dir = TempDir::new("globe-guard");
    let product = ProductConfig::from_json(PRODUCT_FILE).unwrap();
    let app_initial = crate::app_config().initial_settings;
    let catalog = ModelCatalog::from_json(CATALOG_FILE).unwrap();
    let runtime = start_minimal_runtime(&dir, &product, catalog, None);

    let mut saved = SavedDictation::for_new_user_on(
        &product,
        &app_initial,
        DesktopPlatform::Macos,
        vec!["en".to_owned()],
    )
    .unwrap();
    saved.hotkeys = vec![SavedHotkey {
        id: "dictate".to_owned(),
        modifiers: vec!["fn".to_owned()],
        key: None,
        trigger_mode: "hold-to-talk".to_owned(),
    }];

    let failing_globe = RecordingGlobeGuard::new(true);
    let active_paste_shortcut = Mutex::new(PasteShortcut::Standard);
    let mut paste_configured = false;
    apply::apply_saved_settings(
        &product,
        DesktopPlatform::Macos,
        Some(&failing_globe),
        &active_paste_shortcut,
        |_, _| {
            paste_configured = true;
            Ok(())
        },
        Vec::new(),
        &runtime,
        &saved,
    )
    .unwrap();
    assert_eq!(failing_globe.events(), ["hold"]);
    assert!(paste_configured);

    saved.hotkeys = vec![SavedHotkey {
        id: "dictate".to_owned(),
        modifiers: vec!["fn".to_owned()],
        key: Some("space".to_owned()),
        trigger_mode: "toggle-on-press".to_owned(),
    }];
    let globe = RecordingGlobeGuard::new(false);
    apply::apply_saved_settings(
        &product,
        DesktopPlatform::Macos,
        Some(&globe),
        &active_paste_shortcut,
        |_, _| Ok(()),
        Vec::new(),
        &runtime,
        &saved,
    )
    .unwrap();
    assert_eq!(globe.events(), ["release"]);
}

#[test]
fn applying_settings_keeps_previous_paste_shortcut_when_configure_paste_or_validation_fails() {
    let dir = TempDir::new("apply-failure-rollback");
    let product = ProductConfig::from_json(PRODUCT_FILE).unwrap();
    let app_initial = crate::app_config().initial_settings;
    let catalog = ModelCatalog::from_json(CATALOG_FILE).unwrap();
    let (history, pruned_rx) = CountingHistoryStore::new();
    let runtime = start_minimal_runtime(
        &dir,
        &product,
        catalog,
        Some(Arc::clone(&history) as Arc<dyn HistoryStore>),
    );

    let mut saved = SavedDictation::for_new_user_on(
        &product,
        &app_initial,
        DesktopPlatform::Linux,
        vec!["en".to_owned()],
    )
    .unwrap();
    saved.paste_shortcut = Some("shift-insert".to_owned());

    let active_paste_shortcut = Mutex::new(PasteShortcut::Standard);
    let err = apply::apply_saved_settings(
        &product,
        DesktopPlatform::Linux,
        None,
        &active_paste_shortcut,
        |_, _| Err(AppError::unsupported("shift-insert unavailable")),
        Vec::new(),
        &runtime,
        &saved,
    )
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Unsupported);
    assert_eq!(
        *active_paste_shortcut.lock().unwrap(),
        PasteShortcut::Standard
    );
    assert!(
        pruned_rx.try_recv().is_err(),
        "runtime.configure must not be invoked after configure_paste fails"
    );

    let mut invalid = saved;
    invalid.languages = vec!["not a valid language tag!!!".to_owned()];
    let globe = RecordingGlobeGuard::new(false);
    let mut paste_called = false;
    let err = apply::apply_saved_settings(
        &product,
        DesktopPlatform::Linux,
        Some(&globe),
        &active_paste_shortcut,
        |_, _| {
            paste_called = true;
            Ok(())
        },
        Vec::new(),
        &runtime,
        &invalid,
    )
    .unwrap_err();
    assert_eq!(err.kind, ErrorKind::Validation);
    assert!(globe.events().is_empty());
    assert!(!paste_called);
    assert_eq!(
        *active_paste_shortcut.lock().unwrap(),
        PasteShortcut::Standard
    );
}

#[test]
fn shipped_product_and_catalog_assemble_every_package_config_and_new_user_settings() {
    let dir = TempDir::new("shipped-assembly");
    let product = ProductConfig::from_json(PRODUCT_FILE).unwrap();
    let catalog = ModelCatalog::from_json(CATALOG_FILE).unwrap();
    assert!(!catalog.entries().is_empty());

    let _audio = product.package::<AudioConfig>().unwrap();
    let _models = product.package::<ModelsConfig>().unwrap();
    let _recognition = product.package::<RecognitionTuning>().unwrap();
    let _llm_local = product.package::<LlmLocalConfig>().unwrap();
    let _cloud_llm = product.package::<CloudLlmConfig>().unwrap();
    let _cloud_asr = product.package::<CloudAsrConfig>().unwrap();
    let _pipeline = product.package::<PipelineConfig>().unwrap();
    let _runtime_cfg = product.package::<RuntimeConfig>().unwrap();

    let app_initial = crate::app_config().initial_settings;
    let runtime = start_minimal_runtime(&dir, &product, catalog, None);

    for platform in DesktopPlatform::ALL.iter().copied() {
        let mut saved = SavedDictation::for_new_user_on(
            &product,
            &app_initial,
            platform,
            vec!["en".to_owned()],
        )
        .unwrap();
        saved.fill_missing_defaults(&product, platform);
        let active_paste_shortcut = Mutex::new(PasteShortcut::Standard);
        apply::apply_saved_settings(
            &product,
            platform,
            None,
            &active_paste_shortcut,
            |_, _| Ok(()),
            Vec::new(),
            &runtime,
            &saved,
        )
        .unwrap_or_else(|err| panic!("failed applying shipped settings for {platform:?}: {err}"));
    }
}
