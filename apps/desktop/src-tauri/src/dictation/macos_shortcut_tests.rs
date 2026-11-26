use std::env;
use std::fs;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use dictation_api::{AudioCaptureSession, HotkeySource, ShortcutListener, TextInjector};
use dictation_types::{
    AudioCaptureConfig, AudioDevice, HotkeyBinding, HotkeyNotice, HotkeyTriggerMode, InsertMethod,
    InsertOutcome, ModeId, ModifierKey, ShortcutEvent, ShortcutId, ShortcutState,
};
use platform_macos::keys::{flags, vk};
use platform_macos::{Disposition, InputEvent, InputKind, MacosHotkeySource};

use super::saved::SavedHotkey;
use super::*;

const LEFT_SHIFT: u64 = flags::SHIFT | flags::LEFT_SHIFT;
const LEFT_CONTROL: u64 = flags::CONTROL | flags::LEFT_CONTROL;
const LEFT_OPTION: u64 = flags::OPTION | flags::LEFT_OPTION;

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = env::temp_dir().join(format!(
            "voicedeck-macos-shortcut-{label}-{}-{}",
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
        Err(AppError::unsupported("not used in shortcut test"))
    }
}

struct StubInjector;

impl TextInjector for StubInjector {
    fn insert(&self, _text: &str, method: InsertMethod) -> AppResult<InsertOutcome> {
        Ok(InsertOutcome::success(method))
    }
}

struct ObservedMacosHotkeys {
    inner: MacosHotkeySource,
    delivered: Sender<ShortcutEvent>,
}

impl ObservedMacosHotkeys {
    fn new() -> (Arc<Self>, Receiver<ShortcutEvent>) {
        let (tx, rx) = channel();
        (
            Arc::new(Self {
                inner: MacosHotkeySource::unwatched(),
                delivered: tx,
            }),
            rx,
        )
    }

    fn handle_input(&self, input: InputEvent) -> Disposition {
        self.inner.handle_input(input)
    }

    fn is_listening(&self) -> bool {
        self.inner.is_listening()
    }
}

impl HotkeySource for ObservedMacosHotkeys {
    fn register(&self, binding: HotkeyBinding) -> AppResult<()> {
        self.inner.register(binding)
    }

    fn unregister(&self, id: &ShortcutId) -> AppResult<bool> {
        self.inner.unregister(id)
    }

    fn clear(&self) -> AppResult<()> {
        self.inner.clear()
    }

    fn list_bindings(&self) -> AppResult<Vec<HotkeyBinding>> {
        self.inner.list_bindings()
    }

    fn listen(&self, mut listener: ShortcutListener) -> AppResult<()> {
        let delivered = self.delivered.clone();
        self.inner.listen(Box::new(move |notice| {
            if let HotkeyNotice::Shortcut(event) = &notice {
                let _ = delivered.send(event.clone());
            }
            listener(notice);
        }))
    }

    fn stop_listening(&self) -> AppResult<()> {
        self.inner.stop_listening()
    }
}

fn start_macos_runtime(
    dir: &TempDir,
    product: &ProductConfig,
    hotkeys: Arc<ObservedMacosHotkeys>,
) -> (DictationRuntime, Receiver<RuntimeEvent>) {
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
    let (tx, rx) = channel();
    let runtime = DictationRuntime::start(
        RuntimeDeps {
            audio: Arc::new(StubAudio),
            system_audio: None,
            injector: Arc::new(StubInjector),
            hotkeys: hotkeys as Arc<dyn HotkeySource>,
            models: models as Arc<dyn ModelStore>,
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
            history: None,
            recordings_dir: None,
            learning: None,
            audio_muter: None,
            sound_cues: None,
        },
        Arc::new(move |event| {
            let _ = tx.send(event.clone());
        }),
    );
    (runtime, rx)
}

fn wait_for_bindings(hotkeys: &ObservedMacosHotkeys, expected: &[HotkeyBinding]) {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if hotkeys.is_listening() && hotkeys.list_bindings().unwrap() == expected {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for bindings {expected:?}; current={:?}, listening={}",
            hotkeys.list_bindings(),
            hotkeys.is_listening()
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn next_shortcut(rx: &Receiver<ShortcutEvent>) -> ShortcutEvent {
    rx.recv_timeout(Duration::from_secs(3))
        .expect("expected shortcut event")
}

fn next_runtime_event(rx: &Receiver<RuntimeEvent>) -> RuntimeEvent {
    rx.recv_timeout(Duration::from_secs(3))
        .expect("expected runtime event")
}

#[test]
fn macos_shipped_settings_register_dictate_translate_and_ask_cleanly() {
    let dir = TempDir::new("shipped");
    let product = ProductConfig::from_json(PRODUCT_FILE).unwrap();
    let app_initial = crate::app_config().initial_settings;
    let (hotkeys, shortcut_rx) = ObservedMacosHotkeys::new();
    let (runtime, runtime_rx) = start_macos_runtime(&dir, &product, Arc::clone(&hotkeys));

    let saved = SavedDictation::for_new_user_on(
        &product,
        &app_initial,
        DesktopPlatform::Macos,
        vec!["en".to_owned()],
    )
    .unwrap();
    let active_paste = Mutex::new(PasteShortcut::Standard);
    apply::apply_saved_settings(
        &product,
        DesktopPlatform::Macos,
        None,
        &active_paste,
        |_, _| Ok(()),
        Vec::new(),
        &runtime,
        &saved,
    )
    .unwrap();

    let expected_bindings = vec![
        HotkeyBinding::standalone_modifier(
            ShortcutId::new("dictate"),
            ModifierKey::Fn,
            HotkeyTriggerMode::ToggleOnPress,
        ),
        HotkeyBinding::modifier_combination(
            ShortcutId::new("translate"),
            vec![ModifierKey::Fn, ModifierKey::LeftShift],
            HotkeyTriggerMode::ToggleOnPress,
        )
        .with_mode(ModeId::new("translate")),
        HotkeyBinding::combination(
            ShortcutId::new("ask"),
            vec![ModifierKey::Fn],
            dictation_types::KeyCode::Space,
            HotkeyTriggerMode::ToggleOnPress,
        )
        .with_mode(ModeId::new("ask")),
    ];
    wait_for_bindings(&hotkeys, &expected_bindings);

    let mut ts = 10u64;
    let mut send = |kind: InputKind, modifier_flags: u64| -> Disposition {
        ts += 10;
        hotkeys.handle_input(InputEvent::new(kind, modifier_flags, ts))
    };

    assert_eq!(
        send(InputKind::FlagsChanged { key: vk::FUNCTION }, flags::FN),
        Disposition::Swallow
    );
    assert_eq!(
        send(
            InputKind::KeyDown {
                key: vk::SPACE,
                repeat: false,
            },
            flags::FN,
        ),
        Disposition::Swallow
    );
    assert_eq!(
        send(InputKind::KeyUp { key: vk::SPACE }, flags::FN),
        Disposition::Swallow
    );
    assert_eq!(
        send(InputKind::FlagsChanged { key: vk::FUNCTION }, 0),
        Disposition::Swallow
    );
    let pressed = next_shortcut(&shortcut_rx);
    let released = next_shortcut(&shortcut_rx);
    assert_eq!(pressed.binding_id, ShortcutId::new("ask"));
    assert_eq!(pressed.state, ShortcutState::Pressed);
    assert_eq!(released.binding_id, ShortcutId::new("ask"));
    assert_eq!(released.state, ShortcutState::Released);
    assert!(matches!(
        next_runtime_event(&runtime_rx),
        RuntimeEvent::ModelMissing
    ));

    send(InputKind::FlagsChanged { key: vk::FUNCTION }, flags::FN);
    send(
        InputKind::FlagsChanged { key: vk::SHIFT },
        flags::FN | LEFT_SHIFT,
    );
    send(InputKind::FlagsChanged { key: vk::SHIFT }, flags::FN);
    send(InputKind::FlagsChanged { key: vk::FUNCTION }, 0);

    let pressed = next_shortcut(&shortcut_rx);
    let released = next_shortcut(&shortcut_rx);
    assert_eq!(pressed.binding_id, ShortcutId::new("translate"));
    assert_eq!(pressed.state, ShortcutState::Pressed);
    assert_eq!(released.binding_id, ShortcutId::new("translate"));
    assert_eq!(released.state, ShortcutState::Released);
    assert!(matches!(
        next_runtime_event(&runtime_rx),
        RuntimeEvent::ModelMissing
    ));

    send(InputKind::FlagsChanged { key: vk::FUNCTION }, flags::FN);
    send(InputKind::FlagsChanged { key: vk::FUNCTION }, 0);
    let pressed = next_shortcut(&shortcut_rx);
    let released = next_shortcut(&shortcut_rx);
    assert_eq!(pressed.binding_id, ShortcutId::new("dictate"));
    assert_eq!(pressed.state, ShortcutState::Pressed);
    assert_eq!(released.binding_id, ShortcutId::new("dictate"));
    assert_eq!(released.state, ShortcutState::Released);
    assert!(matches!(
        next_runtime_event(&runtime_rx),
        RuntimeEvent::ModelMissing
    ));

    let mut legacy = saved;
    legacy.hotkeys[1] = SavedHotkey {
        id: "translate".to_owned(),
        modifiers: vec!["left-control".to_owned(), "left-alt".to_owned()],
        key: Some("space".to_owned()),
        trigger_mode: "toggle-on-press".to_owned(),
    };
    assert!(saved_hotkeys::migrate_legacy_macos_translate_hotkey(
        &mut legacy.hotkeys,
        &product,
        DesktopPlatform::Macos,
    ));
    legacy.fill_missing_defaults(&product, DesktopPlatform::Macos);
    apply::apply_saved_settings(
        &product,
        DesktopPlatform::Macos,
        None,
        &active_paste,
        |_, _| Ok(()),
        Vec::new(),
        &runtime,
        &legacy,
    )
    .unwrap();
    wait_for_bindings(&hotkeys, &expected_bindings);

    assert_eq!(
        send(InputKind::FlagsChanged { key: vk::CONTROL }, LEFT_CONTROL),
        Disposition::PassThrough
    );
    assert_eq!(
        send(
            InputKind::FlagsChanged { key: vk::OPTION },
            LEFT_CONTROL | LEFT_OPTION,
        ),
        Disposition::PassThrough
    );
    assert_eq!(
        send(
            InputKind::KeyDown {
                key: vk::SPACE,
                repeat: false,
            },
            LEFT_CONTROL | LEFT_OPTION,
        ),
        Disposition::PassThrough
    );
    assert_eq!(
        send(
            InputKind::KeyUp { key: vk::SPACE },
            LEFT_CONTROL | LEFT_OPTION,
        ),
        Disposition::PassThrough
    );
    send(InputKind::FlagsChanged { key: vk::OPTION }, LEFT_CONTROL);
    send(InputKind::FlagsChanged { key: vk::CONTROL }, 0);

    send(InputKind::FlagsChanged { key: vk::FUNCTION }, flags::FN);
    send(
        InputKind::FlagsChanged { key: vk::SHIFT },
        flags::FN | LEFT_SHIFT,
    );
    send(InputKind::FlagsChanged { key: vk::SHIFT }, flags::FN);
    send(InputKind::FlagsChanged { key: vk::FUNCTION }, 0);
    let pressed = next_shortcut(&shortcut_rx);
    let released = next_shortcut(&shortcut_rx);
    assert_eq!(pressed.binding_id, ShortcutId::new("translate"));
    assert_eq!(pressed.state, ShortcutState::Pressed);
    assert_eq!(released.binding_id, ShortcutId::new("translate"));
    assert_eq!(released.state, ShortcutState::Released);
    assert!(shortcut_rx.try_recv().is_err());
}
