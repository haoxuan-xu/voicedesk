use std::cell::RefCell;
use std::env;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use configuration::{DesktopPlatform, ProductConfig};
use dictation_types::{AppError, AppResult, DeviceId, RecordingSource};
use serde_json::{Map, Value, json};

use super::saved::{SavedDictation, SavedHotkey, TRANSLATE_SHORTCUT_ID};
use super::saved_hotkeys::{
    MACOS_TRANSLATE_HOTKEY_MIGRATED_KEY, SettingsStore, load_dictation_from_store,
    save_dictation_to_store,
};
use super::{PRODUCT_FILE, SAVED_KEY};

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let dir = env::temp_dir().join(format!(
            "voicedeck-settings-migration-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct DiskSettingsStore {
    path: PathBuf,
    entries: RefCell<Map<String, Value>>,
    save_calls: AtomicUsize,
}

impl DiskSettingsStore {
    fn open(path: PathBuf) -> Self {
        let entries = if path.exists() {
            let text = fs::read_to_string(&path).unwrap();
            serde_json::from_str::<Map<String, Value>>(&text).unwrap()
        } else {
            Map::new()
        };
        Self {
            path,
            entries: RefCell::new(entries),
            save_calls: AtomicUsize::new(0),
        }
    }

    fn write_initial(label: &str, initial: Value) -> (TempDir, Self) {
        let dir = TempDir::new(label);
        let path = dir.0.join("settings.json");
        fs::write(&path, serde_json::to_string_pretty(&initial).unwrap()).unwrap();
        (dir, Self::open(path))
    }

    fn save_count(&self) -> usize {
        self.save_calls.load(Ordering::SeqCst)
    }

    fn read_disk_json(&self) -> Value {
        serde_json::from_str(&fs::read_to_string(&self.path).unwrap()).unwrap()
    }
}

impl SettingsStore for DiskSettingsStore {
    fn get(&self, key: &str) -> Option<Value> {
        self.entries.borrow().get(key).cloned()
    }

    fn set(&self, key: &str, value: Value) {
        self.entries.borrow_mut().insert(key.to_owned(), value);
    }

    fn save(&self) -> AppResult<()> {
        self.save_calls.fetch_add(1, Ordering::SeqCst);
        let text = serde_json::to_string_pretty(&*self.entries.borrow())
            .map_err(|err| AppError::storage(err.to_string()))?;
        fs::write(&self.path, text).map_err(|err| AppError::storage(err.to_string()))
    }
}

fn test_configs() -> (ProductConfig, crate::InitialSettings) {
    let product = ProductConfig::from_json(PRODUCT_FILE).unwrap();
    let app_initial = crate::app_config().initial_settings;
    (product, app_initial)
}

fn legacy_macos_translate_hotkey() -> SavedHotkey {
    SavedHotkey {
        id: TRANSLATE_SHORTCUT_ID.to_owned(),
        modifiers: vec!["left-control".to_owned(), "left-alt".to_owned()],
        key: Some("space".to_owned()),
        trigger_mode: "toggle-on-press".to_owned(),
    }
}

fn macos_settings_with_translate(translate: SavedHotkey) -> SavedDictation {
    let (product, app_initial) = test_configs();
    let mut saved = SavedDictation::for_new_user_on(
        &product,
        &app_initial,
        DesktopPlatform::Macos,
        vec!["en".to_owned()],
    )
    .unwrap();
    saved.hotkeys = vec![
        SavedHotkey {
            id: "dictate".to_owned(),
            modifiers: vec!["fn".to_owned()],
            key: None,
            trigger_mode: "toggle-on-press".to_owned(),
        },
        translate,
    ];
    saved
}

#[test]
fn macos_legacy_translate_migrates_once_persists_flag_and_respects_manual_revert() {
    let (product, _) = test_configs();
    let initial_saved = macos_settings_with_translate(legacy_macos_translate_hotkey());
    let (_dir, store) = DiskSettingsStore::write_initial(
        "once-and-revert",
        json!({ SAVED_KEY: initial_saved, "onboardingDone": true }),
    );
    let path = store.path.clone();

    let loaded =
        load_dictation_from_store(&store, SAVED_KEY, &product, DesktopPlatform::Macos).unwrap();
    assert_eq!(loaded.hotkeys[1].modifiers, vec!["fn", "left-shift"]);
    assert_eq!(loaded.hotkeys[1].key, None);
    assert_eq!(loaded.hotkeys[1].trigger_mode, "toggle-on-press");
    assert_eq!(store.save_count(), 1);

    let on_disk = store.read_disk_json();
    assert_eq!(on_disk[MACOS_TRANSLATE_HOTKEY_MIGRATED_KEY], json!(true));
    assert_eq!(on_disk["onboardingDone"], json!(true));
    assert_eq!(
        on_disk[SAVED_KEY]["hotkeys"][1]["modifiers"],
        json!(["fn", "left-shift"])
    );
    assert_eq!(on_disk[SAVED_KEY]["hotkeys"][1]["key"], Value::Null);

    let reopened = DiskSettingsStore::open(path.clone());
    let second =
        load_dictation_from_store(&reopened, SAVED_KEY, &product, DesktopPlatform::Macos).unwrap();
    assert_eq!(second.hotkeys[1].modifiers, vec!["fn", "left-shift"]);
    assert_eq!(second.hotkeys[1].key, None);
    assert_eq!(reopened.save_count(), 0);

    let mut manual_revert = second;
    manual_revert.hotkeys[1] = legacy_macos_translate_hotkey();
    save_dictation_to_store(&reopened, SAVED_KEY, &manual_revert, DesktopPlatform::Macos).unwrap();
    assert_eq!(reopened.save_count(), 1);

    let after_revert = DiskSettingsStore::open(path);
    let reloaded =
        load_dictation_from_store(&after_revert, SAVED_KEY, &product, DesktopPlatform::Macos)
            .unwrap();
    assert_eq!(
        reloaded.hotkeys[1].modifiers,
        vec!["left-control", "left-alt"]
    );
    assert_eq!(reloaded.hotkeys[1].key.as_deref(), Some("space"));
    assert_eq!(reloaded.hotkeys[1].trigger_mode, "toggle-on-press");
    assert_eq!(after_revert.save_count(), 0);
}

#[test]
fn macos_migration_skips_custom_bindings_collisions_new_saves_and_other_platforms() {
    let (product, app_initial) = test_configs();

    for (label, custom) in [
        (
            "custom-mode",
            SavedHotkey {
                id: TRANSLATE_SHORTCUT_ID.to_owned(),
                modifiers: vec!["left-control".to_owned(), "left-alt".to_owned()],
                key: Some("space".to_owned()),
                trigger_mode: "hold-to-talk".to_owned(),
            },
        ),
        (
            "custom-keys",
            SavedHotkey {
                id: TRANSLATE_SHORTCUT_ID.to_owned(),
                modifiers: vec!["left-meta".to_owned(), "left-shift".to_owned()],
                key: Some("t".to_owned()),
                trigger_mode: "toggle-on-press".to_owned(),
            },
        ),
        (
            "custom-sides",
            SavedHotkey {
                id: TRANSLATE_SHORTCUT_ID.to_owned(),
                modifiers: vec!["right-control".to_owned(), "right-alt".to_owned()],
                key: Some("space".to_owned()),
                trigger_mode: "toggle-on-press".to_owned(),
            },
        ),
    ] {
        let saved = macos_settings_with_translate(custom.clone());
        let (_dir, store) = DiskSettingsStore::write_initial(label, json!({ SAVED_KEY: saved }));
        let loaded =
            load_dictation_from_store(&store, SAVED_KEY, &product, DesktopPlatform::Macos).unwrap();
        assert_eq!(loaded.hotkeys[1].modifiers, custom.modifiers, "{label}");
        assert_eq!(loaded.hotkeys[1].key, custom.key, "{label}");
        assert_eq!(
            loaded.hotkeys[1].trigger_mode, custom.trigger_mode,
            "{label}"
        );
        assert_eq!(
            store.read_disk_json()[MACOS_TRANSLATE_HOTKEY_MIGRATED_KEY],
            json!(true),
            "{label}"
        );
    }

    let mut colliding = macos_settings_with_translate(legacy_macos_translate_hotkey());
    colliding.hotkeys[0] = SavedHotkey {
        id: "dictate".to_owned(),
        modifiers: vec!["fn".to_owned(), "left-shift".to_owned()],
        key: None,
        trigger_mode: "toggle-on-press".to_owned(),
    };
    let (_dir, store) =
        DiskSettingsStore::write_initial("colliding", json!({ SAVED_KEY: colliding }));
    let loaded =
        load_dictation_from_store(&store, SAVED_KEY, &product, DesktopPlatform::Macos).unwrap();
    assert_eq!(
        loaded.hotkeys[1].modifiers,
        vec!["left-control", "left-alt"]
    );
    assert_eq!(loaded.hotkeys[1].key.as_deref(), Some("space"));
    assert_eq!(
        store.read_disk_json()[MACOS_TRANSLATE_HOTKEY_MIGRATED_KEY],
        json!(true)
    );

    let (_fresh_dir, fresh_store) = DiskSettingsStore::write_initial("fresh-save", json!({}));
    let fresh_path = fresh_store.path.clone();
    let fresh_saved = macos_settings_with_translate(legacy_macos_translate_hotkey());
    save_dictation_to_store(
        &fresh_store,
        SAVED_KEY,
        &fresh_saved,
        DesktopPlatform::Macos,
    )
    .unwrap();
    assert_eq!(
        fresh_store.read_disk_json()[MACOS_TRANSLATE_HOTKEY_MIGRATED_KEY],
        json!(true)
    );
    let fresh_reopened = DiskSettingsStore::open(fresh_path);
    let reloaded =
        load_dictation_from_store(&fresh_reopened, SAVED_KEY, &product, DesktopPlatform::Macos)
            .unwrap();
    assert_eq!(
        reloaded.hotkeys[1].modifiers,
        vec!["left-control", "left-alt"]
    );
    assert_eq!(reloaded.hotkeys[1].key.as_deref(), Some("space"));
    assert_eq!(fresh_reopened.save_count(), 0);

    for platform in [DesktopPlatform::Windows, DesktopPlatform::Linux] {
        let mut saved = SavedDictation::for_new_user_on(
            &product,
            &app_initial,
            platform,
            vec!["en".to_owned()],
        )
        .unwrap();
        saved.hotkeys = vec![
            SavedHotkey {
                id: "dictate".to_owned(),
                modifiers: vec!["right-control".to_owned()],
                key: None,
                trigger_mode: "toggle-on-press".to_owned(),
            },
            legacy_macos_translate_hotkey(),
        ];
        let (_dir, store) =
            DiskSettingsStore::write_initial(platform.as_str(), json!({ SAVED_KEY: saved }));
        let loaded = load_dictation_from_store(&store, SAVED_KEY, &product, platform).unwrap();
        assert_eq!(loaded.hotkeys[0].modifiers, vec!["right-control"]);
        assert_eq!(loaded.hotkeys[0].key, None);
        assert_eq!(
            loaded.hotkeys[1].modifiers,
            vec!["left-control", "left-alt"]
        );
        assert_eq!(loaded.hotkeys[1].key.as_deref(), Some("space"));
        assert_eq!(store.save_count(), 0);
        assert!(
            store
                .read_disk_json()
                .get(MACOS_TRANSLATE_HOTKEY_MIGRATED_KEY)
                .is_none()
        );
    }
}

#[test]
fn saved_system_audio_migrates_once_to_microphone_and_preserves_other_settings() {
    let (product, app_initial) = test_configs();

    for platform in [
        DesktopPlatform::Macos,
        DesktopPlatform::Windows,
        DesktopPlatform::Linux,
    ] {
        let mut saved = SavedDictation::for_new_user_on(
            &product,
            &app_initial,
            platform,
            vec!["en".to_owned()],
        )
        .unwrap();
        saved.recording_source = Some("system-audio".to_owned());
        saved.microphone = Some("usb-mic".to_owned());

        let mut initial = json!({
            SAVED_KEY: saved,
            "onboardingDone": true,
        });
        if platform == DesktopPlatform::Macos {
            initial[MACOS_TRANSLATE_HOTKEY_MIGRATED_KEY] = json!(true);
        }

        let (_dir, store) = DiskSettingsStore::write_initial(
            &format!("system-audio-{}", platform.as_str()),
            initial,
        );
        let path = store.path.clone();

        let loaded = load_dictation_from_store(&store, SAVED_KEY, &product, platform).unwrap();
        assert_eq!(
            loaded.recording_source.as_deref(),
            Some("microphone"),
            "{}",
            platform.as_str()
        );
        assert_eq!(loaded.microphone.as_deref(), Some("usb-mic"));
        let applied = loaded.apply_on(&product, &app_initial, platform).unwrap();
        assert_eq!(
            applied.settings.recording_source,
            Some(RecordingSource::Microphone)
        );
        assert_eq!(
            applied.settings.preferred_device_id,
            Some(DeviceId::new("usb-mic"))
        );
        assert_eq!(store.save_count(), 1, "{}", platform.as_str());

        let on_disk = store.read_disk_json();
        assert_eq!(on_disk[SAVED_KEY]["recordingSource"], json!("microphone"));
        assert_eq!(on_disk[SAVED_KEY]["microphone"], json!("usb-mic"));
        assert_eq!(on_disk["onboardingDone"], json!(true));
        if platform != DesktopPlatform::Macos {
            assert!(on_disk.get(MACOS_TRANSLATE_HOTKEY_MIGRATED_KEY).is_none());
        }

        let reopened = DiskSettingsStore::open(path);
        let second = load_dictation_from_store(&reopened, SAVED_KEY, &product, platform).unwrap();
        assert_eq!(second.recording_source.as_deref(), Some("microphone"));
        assert_eq!(reopened.save_count(), 0, "{}", platform.as_str());
    }
}

#[test]
fn macos_combined_legacy_translate_and_system_audio_migrate_in_one_save() {
    let (product, _) = test_configs();
    let mut initial_saved = macos_settings_with_translate(legacy_macos_translate_hotkey());
    initial_saved.recording_source = Some("system-audio".to_owned());
    let (_dir, store) = DiskSettingsStore::write_initial(
        "combined-macos-migration",
        json!({ SAVED_KEY: initial_saved }),
    );
    let path = store.path.clone();

    let loaded =
        load_dictation_from_store(&store, SAVED_KEY, &product, DesktopPlatform::Macos).unwrap();
    assert_eq!(loaded.recording_source.as_deref(), Some("microphone"));
    assert_eq!(loaded.hotkeys[1].modifiers, vec!["fn", "left-shift"]);
    assert_eq!(loaded.hotkeys[1].key, None);
    assert_eq!(store.save_count(), 1);

    let on_disk = store.read_disk_json();
    assert_eq!(on_disk[SAVED_KEY]["recordingSource"], json!("microphone"));
    assert_eq!(
        on_disk[SAVED_KEY]["hotkeys"][1]["modifiers"],
        json!(["fn", "left-shift"])
    );
    assert_eq!(on_disk[MACOS_TRANSLATE_HOTKEY_MIGRATED_KEY], json!(true));

    let reopened = DiskSettingsStore::open(path);
    let second =
        load_dictation_from_store(&reopened, SAVED_KEY, &product, DesktopPlatform::Macos).unwrap();
    assert_eq!(second.recording_source.as_deref(), Some("microphone"));
    assert_eq!(reopened.save_count(), 0);
}

#[test]
fn system_audio_migration_returns_microphone_even_when_store_save_fails() {
    struct FailingSaveStore {
        entries: RefCell<Map<String, Value>>,
    }

    impl SettingsStore for FailingSaveStore {
        fn get(&self, key: &str) -> Option<Value> {
            self.entries.borrow().get(key).cloned()
        }

        fn set(&self, key: &str, value: Value) {
            self.entries.borrow_mut().insert(key.to_owned(), value);
        }

        fn save(&self) -> AppResult<()> {
            Err(AppError::storage("disk is read-only"))
        }
    }

    let (product, app_initial) = test_configs();
    let mut saved = SavedDictation::for_new_user_on(
        &product,
        &app_initial,
        DesktopPlatform::Linux,
        vec!["en".to_owned()],
    )
    .unwrap();
    saved.recording_source = Some("system-audio".to_owned());

    let mut map = Map::new();
    map.insert(SAVED_KEY.to_owned(), serde_json::to_value(saved).unwrap());
    let store = FailingSaveStore {
        entries: RefCell::new(map),
    };

    let loaded =
        load_dictation_from_store(&store, SAVED_KEY, &product, DesktopPlatform::Linux).unwrap();
    assert_eq!(loaded.recording_source.as_deref(), Some("microphone"));
    let applied = loaded
        .apply_on(&product, &app_initial, DesktopPlatform::Linux)
        .unwrap();
    assert_eq!(
        applied.settings.recording_source,
        Some(RecordingSource::Microphone)
    );
}

#[test]
fn missing_or_microphone_recording_source_does_not_trigger_migration_write() {
    let (product, app_initial) = test_configs();
    let current = SavedDictation::for_new_user_on(
        &product,
        &app_initial,
        DesktopPlatform::Linux,
        vec!["en".to_owned()],
    )
    .unwrap();

    let mut legacy_saved = serde_json::to_value(&current).unwrap();
    legacy_saved
        .as_object_mut()
        .unwrap()
        .remove("recordingSource");
    let (_legacy_dir, legacy_store) = DiskSettingsStore::write_initial(
        "missing-recording-source",
        json!({ SAVED_KEY: legacy_saved }),
    );
    let loaded_legacy =
        load_dictation_from_store(&legacy_store, SAVED_KEY, &product, DesktopPlatform::Linux)
            .unwrap();
    assert_eq!(loaded_legacy.recording_source, None);
    assert_eq!(legacy_store.save_count(), 0);
    let applied_legacy = loaded_legacy
        .apply_on(&product, &app_initial, DesktopPlatform::Linux)
        .unwrap();
    assert_eq!(
        applied_legacy.settings.recording_source,
        Some(product.initial_settings.recording_source)
    );
    assert_eq!(
        applied_legacy.settings.recording_source,
        Some(RecordingSource::Microphone)
    );

    let (_mic_dir, mic_store) =
        DiskSettingsStore::write_initial("already-microphone", json!({ SAVED_KEY: current }));
    let loaded_mic =
        load_dictation_from_store(&mic_store, SAVED_KEY, &product, DesktopPlatform::Windows)
            .unwrap();
    assert_eq!(loaded_mic.recording_source.as_deref(), Some("microphone"));
    assert_eq!(mic_store.save_count(), 0);
}
